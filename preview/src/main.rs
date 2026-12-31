//! Renders the dashboard on the host with the software rasterizer, over a
//! made-up library: `flux-preview <library dir> <out dir>`.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use flux_core::app::Overlay;
use flux_core::input::{PadState, pad};
use flux_core::splash::Splash;
use flux_core::avatar::{self, Puppet};
use flux_core::idle::{self, Clip};
use flux_core::platform::{Exit, LaunchKind, Platform, Profile, SystemInfo, Temperatures, Volume};
use flux_core::{App, Redraw};
use xbox360_draw::draw::{DrawList, Rgba8};
use xbox360_raster::{RenderTarget, SoftwareRenderer};

struct Host {
    root: PathBuf,
    avatar: Option<Option<Box<Puppet>>>,
}

impl Platform for Host {
    fn full_resolution(&self) -> bool {
        frame_size().1 > 720
    }

    fn volumes(&self) -> Vec<Volume> {
        let gib = 1 << 30;
        ["Hard drive", "USB 1"]
            .iter()
            .zip(["hdd", "usb"])
            .map(|(name, dir)| Volume { name: name.to_string(), root: self.root.join(dir), total: 232 * gib, free: 87 * gib })
            .collect()
    }

    fn home_dir(&self) -> PathBuf {
        self.root.join("home")
    }

    fn launch(&mut self, path: &Path, _kind: LaunchKind) -> Result<(), String> {
        Err(format!("Preview cannot start {}", path.display()))
    }

    /// The preview is taken to have DashLaunch, so that trainers are offered.
    fn runs_trainers(&self) -> bool {
        true
    }

    fn arm_trainer(&mut self, trainer: Option<(PathBuf, u32, bool)>) {
        if let Some((path, cheats, menu)) = trainer {
            println!("trainer armed: {} with cheats {cheats:08x}, menu on {}", path.display(), menu);
        }
    }

    fn set_tray(&mut self, _open: bool) -> Result<(), String> {
        Ok(())
    }

    /// `FLUX_PREVIEW_DISC` names a folder to stand in for the disc drive.
    fn disc_root(&self) -> Option<PathBuf> {
        std::env::var_os("FLUX_PREVIEW_DISC").map(PathBuf::from)
    }

    fn system_info(&self) -> SystemInfo {
        SystemInfo {
            console: "Jasper (preview)".into(),
            kernel: "2.0.17559.0".into(),
            address: Some([192, 168, 1, 42]),
            temperatures: Some(Temperatures { cpu: 52.0, gpu: 48.0, memory: 46.0, board: 38.0, fan: 35 }),
        }
    }

    /// Covers are only fetched when asked for, so that screenshots do not
    /// depend on the network.
    fn online(&self) -> bool {
        std::env::var_os("FLUX_PREVIEW_ONLINE").is_some()
    }

    fn note(&mut self, line: &str) {
        println!("{line}");
    }

    fn on_usb(&self) -> bool {
        std::env::var_os("FLUX_PREVIEW_USB").is_some()
    }

    /// Setup is shown a console with Aurora as its dashboard and no Original
    /// Xbox partition.
    fn console_setup(&self) -> flux_core::setup::Console {
        flux_core::setup::Console {
            dash_launch: true,
            own: Some(r"\Device\Harddisk0\Partition1\Homebrew\flux\flux.xex".into()),
            ini_drives: vec![self.root.join("hdd")],
            hard_drive: Some(self.root.join("hdd")),
            compat: Some(self.root.join("hddx")),
            format: Some(|| Err("the preview has no partition".into())),
        }
    }

    fn profile(&mut self) -> Option<Profile> {
        Some(Profile { name: "Player1".into(), gamerscore: 1250, picture: None })
    }

    fn sign_in(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn load_avatar(&mut self, height: u32) {
        self.avatar = Some(load_avatar(&self.home_dir(), height));
    }

    fn avatar(&mut self) -> Option<Option<Box<Puppet>>> {
        self.avatar.take()
    }

    fn local_time(&self) -> (u8, u8) {
        (20, 41)
    }

    fn exit(&mut self, _how: Exit) -> Result<(), String> {
        Err("Preview has nothing to exit to".into())
    }
}

/// The avatar exported to `home`, animated if the console's clips are there
/// too, in `anim`.
fn load_avatar(home: &Path, height: u32) -> Option<Box<Puppet>> {
    avatar::with_export(&home.join("avatar"), |export| {
        let clips: Option<Vec<Clip>> = idle::clips(Puppet::is_female(export)?)
            .iter()
            .map(|id| {
                let read = |kind| std::fs::read(home.join("anim").join(format!("{}.{kind}", id.name()))).ok();
                Clip::parse(&read("clip")?, &read("data")?)
            })
            .collect();
        Puppet::new(export, &clips.unwrap_or_default(), height).map(Box::new)
    })?
}

/// The size frames are drawn at: 720p, or 1080p with `FLUX_PREVIEW_1080P`.
fn frame_size() -> (u32, u32) {
    if std::env::var_os("FLUX_PREVIEW_1080P").is_some() { (1920, 1080) } else { (1280, 720) }
}

struct Preview {
    app: App<Host>,
    renderer: SoftwareRenderer,
    list: DrawList,
    pixels: Vec<Rgba8>,
    out: PathBuf,
}

impl Preview {
    fn frame(&mut self, buttons: u16) -> Redraw {
        let pad = PadState { buttons, ..PadState::default() };
        self.app.update(&pad, 1.0 / 30.0, &mut self.renderer)
    }

    /// Lets animations and loading finish, drawing as the console would.
    fn settle(&mut self) {
        for _ in 0..60 {
            self.app.draw(&mut self.list, frame_size().0, frame_size().1);
            self.frame(0);
            // Pictures are decoded on a thread of their own.
            while self.app.busy() {
                std::thread::sleep(std::time::Duration::from_millis(1));
                self.frame(0);
            }
        }
    }

    fn press(&mut self, buttons: &[u16]) {
        for &button in buttons {
            self.frame(button);
            self.settle();
        }
    }

    fn shot(&mut self, name: &str) {
        self.settle();
        self.snap(name);
    }

    /// A picture of the screen as it is.
    fn snap(&mut self, name: &str) {
        self.app.draw(&mut self.list, frame_size().0, frame_size().1);
        self.write(name);
    }

    /// Writes what is in the list as a picture.
    fn write(&mut self, name: &str) {
        let (width, height) = frame_size();
        let mut target = RenderTarget::new(&mut self.pixels, width, height, width).expect("target layout");
        self.renderer.render(&self.list, &mut target);
        let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
        ppm.extend(self.pixels.iter().flat_map(|p| [p.red(), p.green(), p.blue()]));
        std::fs::write(self.out.join(format!("{name}.ppm")), ppm).expect("write a screenshot");
        let triangles: usize = self.list.commands().iter().map(|c| c.triangles().len()).sum();
        println!("{name}: {} commands, {triangles} triangles", self.list.commands().len());
    }
}

impl Drop for Preview {
    /// Lets what was downloaded reach the drive before the program ends.
    fn drop(&mut self) {
        flux_core::drive::settle();
    }
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let root = PathBuf::from(args.next().expect("library directory"));
    let out = PathBuf::from(args.next().expect("output directory"));
    std::fs::create_dir_all(&out).expect("output directory");
    std::fs::create_dir_all(root.join("home")).expect("home directory");
    // The first-run setup is only pictured when asked for.
    let setup = std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "setup");
    // Settings to start with, such as `boxes=flat`.
    let mut settings = if setup { String::new() } else { "setup=1\n".to_string() };
    // The made-up library has no sounds or icons, and a window saying so would
    // take the presses meant for what is behind it.
    let missing = std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "missing");
    if !missing {
        settings.push_str("warn_missing=0\n");
    }
    // The scenarios' button presses are for the NXE unless a theme is named.
    settings.push_str("theme=nxe\n");
    settings.push_str(&std::env::var("FLUX_PREVIEW_INI").unwrap_or_default());
    std::fs::write(root.join("home").join("flux.ini"), settings).expect("settings");

    let hdd = root.join("hdd");
    let mut renderer = SoftwareRenderer::new();
    let app = App::new(Host { root, avatar: None }, &mut renderer);
    let size = NonZeroU32::new(frame_size().0 * frame_size().1).expect("pixels").get() as usize;
    let mut preview = Preview { app, renderer, list: DrawList::new(), pixels: vec![Rgba8::default(); size], out };

    // `FLUX_PREVIEW_ONLY=setup` pictures the first-run setup. The jobs are not
    // run: how they would look is filled in by hand.
    if setup {
        use flux_core::setup::{Kind, Stage, State, Task};
        preview.shot("setup-welcome");
        preview.press(&[pad::A]);
        preview.shot("setup-dashboard");
        preview.press(&[pad::LEFT, pad::A]);
        preview.shot("setup-extras");
        preview.press(&[pad::DOWN, pad::DOWN, pad::DOWN]);
        preview.shot("setup-extras-go");
        for (name, stage, states) in [
            ("setup-working", Stage::Working, [State::Done("From the next time the console starts"), State::Done("Ready"), State::Working(0.42), State::Waiting]),
            ("setup-done", Stage::Done, [State::Done("From the next time the console starts"), State::Done("Ready"), State::Done("Original Xbox games can be played"), State::Done("Indie games can be played")]),
        ] {
            let shown = preview.app.model.setup.as_mut().expect("setup is up");
            shown.stage = stage;
            shown.since = 0.0;
            shown.tasks = [Kind::Dashboard, Kind::Partition, Kind::Emulator, Kind::Indie].into_iter().zip(states).map(|(kind, state)| Task { kind, state }).collect();
            preview.shot(name);
        }
        let shown = preview.app.model.setup.as_mut().expect("setup is up");
        shown.since = 0.0;
        shown.tasks[2].state = State::Failed("Could not reach ConsoleMods".into());
        preview.shot("setup-failed");
        return;
    }

    // `FLUX_PREVIEW_ONLY=script` does what `FLUX_PREVIEW_KEYS` says, in turn:
    // buttons, `shot=name`, `wait` for what is being fetched, and `do=` a few things.
    if std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "script") {
        use flux_core::app::Action;
        use flux_core::store::{Listing, Page};
        let wait = |preview: &mut Preview| {
            for _ in 0..200 {
                preview.app.draw(&mut preview.list, frame_size().0, frame_size().1);
                preview.frame(0);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let started = std::time::Instant::now();
            while started.elapsed().as_secs() < 90 && (preview.app.model.store.listing == Listing::Loading || preview.app.model.downloading.is_some() || preview.app.model.scanning.is_some()) {
                preview.app.draw(&mut preview.list, frame_size().0, frame_size().1);
                preview.frame(0);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            preview.settle();
        };
        wait(&mut preview);
        for token in std::env::var("FLUX_PREVIEW_KEYS").unwrap_or_default().split(',') {
            let button = match token {
                "up" => pad::UP,
                "down" => pad::DOWN,
                "left" => pad::LEFT,
                "right" => pad::RIGHT,
                "a" => pad::A,
                "b" => pad::B,
                "x" => pad::X,
                "y" => pad::Y,
                "start" => pad::START,
                "lb" => pad::LB,
                "rb" => pad::RB,
                "" => continue,
                "wait" => {
                    wait(&mut preview);
                    continue;
                }
                "do=system" => {
                    preview.app.perform(Action::SystemInfo);
                    continue;
                }
                "do=layout" => {
                    preview.app.perform(Action::StepGameList(1));
                    continue;
                }
                "do=close" => {
                    preview.app.model.overlays.clear();
                    continue;
                }
                page if page.starts_with("page=") => {
                    let page = match &page[5..] {
                        "home" => Page::Home,
                        "homebrew" => Page::Homebrew,
                        "trainers" => Page::Trainers,
                        other => panic!("no page {other}"),
                    };
                    preview.app.model.store.turn_to(page);
                    continue;
                }
                find if find.starts_with("search=") => {
                    preview.app.model.store.search(&find[7..]);
                    continue;
                }
                shot if shot.starts_with("shot=") => {
                    preview.shot(&shot[5..]);
                    continue;
                }
                other => panic!("no step {other}"),
            };
            preview.press(&[button]);
        }
        return;
    }

    // `FLUX_PREVIEW_ONLY=missing` pictures what is said where there are no
    // sounds or icons.
    if missing {
        preview.settle();
        preview.shot("missing");
        // "Don't warn me again", which stops it for good.
        preview.press(&[pad::DOWN, pad::A]);
        preview.shot("missing-dismissed");
        return;
    }

    // `FLUX_PREVIEW_ONLY=splash` pictures what is shown while starting, and it
    // giving way to the dashboard.
    if std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "splash") {
        let mut splash = Splash::new(preview.app.model.config.accent);
        preview.settle();
        for (name, time, leaving) in [("splash-1", 0.35, 0.0), ("splash-2", 0.8, 0.0), ("splash-3", 2.4, 0.0), ("splash-leaving", 2.6, 0.45)] {
            preview.app.draw(&mut preview.list, frame_size().0, frame_size().1);
            if leaving == 0.0 {
                preview.list.clear();
            }
            splash.draw(&mut preview.list, frame_size().0, frame_size().1, time, leaving);
            preview.write(name);
        }
        return;
    }

    // `FLUX_PREVIEW_ONLY=disc`, with `FLUX_PREVIEW_DISC`, pictures what each
    // theme makes of the game in the drive.
    if std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "disc") {
        for _ in 0..100 {
            preview.frame(0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        preview.settle();
        let model = &preview.app.model;
        println!("games: {:?}", model.games.iter().map(|game| game.name.as_str()).collect::<Vec<_>>());
        println!("in drive: {:?}", model.disc_game().map(|game| (game.name.as_str(), game.volume.as_str())));
        preview.shot("disc-home");
        preview.press(&[pad::DOWN, pad::DOWN, pad::DOWN, pad::DOWN]);
        preview.shot("disc-home-last");
        return;
    }
    // `FLUX_PREVIEW_ONLY=covers`, with `FLUX_PREVIEW_ONLINE`, picks another
    // cover for the game `FLUX_PREVIEW_KEYS` reaches, then puts it back.
    if std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "covers") {
        preview.settle();
        while preview.app.model.downloading.is_some() {
            preview.frame(0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        for key in std::env::var("FLUX_PREVIEW_KEYS").unwrap_or_default().split(',') {
            match key {
                "right" => preview.press(&[pad::RIGHT]),
                "left" => preview.press(&[pad::LEFT]),
                _ => {}
            }
        }
        // Until the pictures on the screen have arrived.
        let wait = |preview: &mut Preview| {
            for _ in 0..6000 {
                preview.frame(0);
                let Some(Overlay::Covers(picker)) = preview.app.model.overlays.last() else { break };
                let shown = picker.fronts.iter().skip(picker.first()).take(12);
                if picker.list.is_some() && shown.clone().all(Option::is_some) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            preview.settle();
        };
        let open = |preview: &mut Preview| {
            preview.press(&[pad::RIGHT, pad::RIGHT, pad::RIGHT, pad::A]);
            wait(preview);
        };
        preview.press(&[pad::Y]);
        preview.shot("covers-page");
        open(&mut preview);
        preview.shot("covers");
        preview.press(&[pad::RIGHT]);
        preview.shot("covers-second");
        preview.press(&[pad::DOWN, pad::DOWN]);
        wait(&mut preview);
        preview.shot("covers-further");
        // Back to the first page, and take the third.
        preview.press(&[pad::UP, pad::UP, pad::RIGHT, pad::A]);
        while matches!(preview.app.model.overlays.last(), Some(Overlay::Covers(_))) {
            preview.frame(0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        preview.shot("covers-picked");
        preview.press(&[pad::A]);
        wait(&mut preview);
        preview.shot("covers-again");
        preview.press(&[pad::X]);
        preview.shot("covers-usual");
        return;
    }
    // `FLUX_PREVIEW_ONLY=store` pictures the screen for getting games. With
    // `FLUX_PREVIEW_ONLINE` its pictures are fetched as they would be.
    if std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "store") {
        use flux_core::store::{Listing, Page, Phase};
        preview.settle();
        // Start, down to "Marketplace", open it.
        preview.press(&[pad::START]);
        preview.press(&[pad::DOWN, pad::DOWN, pad::DOWN, pad::DOWN, pad::A]);
        // The NXE and the blades have a tab for it, to press A on.
        use flux_core::config::ThemeKind;
        if matches!(preview.app.model.config.theme, ThemeKind::Nxe | ThemeKind::Blades) {
            preview.shot("store-tab");
            preview.press(&[pad::A]);
        }
        preview.shot("store-loading");
        // The list is read away from the drawing loop.
        while preview.app.model.store.listing == Listing::Loading {
            preview.frame(0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        preview.shot("store-home");
        preview.press(&[pad::RIGHT, pad::RIGHT]);
        preview.shot("store-home-hero");
        preview.press(&[pad::DOWN, pad::DOWN, pad::DOWN, pad::RIGHT]);
        preview.shot("store-home-popular");
        preview.press(&[pad::DOWN]);
        preview.shot("store-home-series");
        preview.press(&[pad::A]);
        preview.shot("store-series");
        preview.press(&[pad::A]);
        preview.shot("store-game");
        preview.press(&[pad::DOWN]);
        preview.shot("store-game-shots");
        preview.press(&[pad::A]);
        preview.shot("store-screenshot");
        preview.press(&[pad::B, pad::DOWN]);
        preview.shot("store-game-similar");
        preview.press(&[pad::UP, pad::UP, pad::UP, pad::UP, pad::UP]);
        // Its add-ons, by the button for them.
        preview.press(&[pad::RIGHT, pad::RIGHT, pad::A]);
        preview.shot("store-addons-list");
        preview.press(&[pad::B, pad::LEFT, pad::LEFT, pad::A]);
        preview.shot("store-offer");
        preview.press(&[pad::B, pad::B, pad::B]);
        preview.press(&[pad::RB]);
        preview.shot("store-games");
        preview.press(&[pad::DOWN, pad::RIGHT, pad::RIGHT]);
        preview.shot("store-games-moved");
        preview.press(&[pad::UP, pad::UP, pad::RIGHT, pad::RIGHT]);
        preview.shot("store-games-chip");
        preview.press(&[pad::DOWN, pad::X]);
        preview.shot("store-games-rated");
        preview.press(&[pad::RB]);
        preview.shot("store-arcade");
        preview.press(&[pad::RB]);
        preview.shot("store-indie");
        preview.press(&[pad::RB]);
        preview.shot("store-addons");
        preview.press(&[pad::A]);
        preview.shot("store-addons-of");
        preview.press(&[pad::B, pad::RB]);
        preview.shot("store-trainers");
        preview.press(&[pad::RB]);
        preview.shot("store-brew-loading");
        while preview.app.model.store.checking() {
            preview.frame(0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        preview.shot("store-brew");
        preview.press(&[pad::A]);
        preview.shot("store-brew-offer");
        preview.press(&[pad::B]);
        // Searching.
        // The keys above may have left the store.
        if !preview.app.model.overlays.iter().any(|overlay| matches!(overlay, Overlay::Store)) {
            preview.press(&[pad::START]);
            preview.press(&[pad::DOWN, pad::DOWN, pad::DOWN, pad::DOWN, pad::A]);
            if matches!(preview.app.model.config.theme, ThemeKind::Nxe | ThemeKind::Blades) {
                preview.press(&[pad::A]);
            }
        }
        preview.app.model.store.turn_to(Page::Home);
        preview.press(&[pad::Y]);
        preview.shot("store-search-keys");
        preview.press(&[pad::B]);
        preview.app.model.store.search("halo");
        preview.shot("store-searched");
        preview.press(&[pad::DOWN, pad::RIGHT]);
        preview.shot("store-searched-moved");
        // A result opens its page.
        preview.press(&[pad::A]);
        preview.shot("store-searched-game");
        preview.press(&[pad::B]);
        // An add-on has no page: it is asked about at once.
        preview.press(&[pad::DOWN, pad::A]);
        preview.shot("store-searched-addon");
        preview.press(&[pad::B]);
        // A game of one file, asked for from its page.
        preview.app.model.store.search("limbo");
        preview.press(&[pad::A, pad::A]);
        preview.shot("store-single-offer");
        preview.press(&[pad::B]);
        // A homebrew package.
        preview.app.model.store.turn_to(Page::Homebrew);
        preview.press(&[pad::A]);
        preview.shot("store-package-offer");
        preview.press(&[pad::B]);
        // A download under way, on a game's page.
        let title = preview.app.model.store.titles.iter().find(|title| title.name.starts_with("Halo")).cloned().expect("a title");
        preview.app.model.store.pretend(title, &hdd, Phase::Downloading, 0.42, 4.1e6);
        preview.shot("store-downloading");
        // Disc images, and the question one asks of someone signed in.
        let account = flux_core::archive::Account { email: "me@example.org".into(), name: "Me".into(), credentials: Default::default() };
        preview.app.model.store.account = Some(account);
        preview.app.model.store.search("grand theft auto v");
        preview.press(&[pad::A]);
        preview.shot("store-disc-page");
        preview.press(&[pad::A]);
        preview.shot("store-disc-choice");
        preview.press(&[pad::UP, pad::UP, pad::UP, pad::UP]);
        preview.shot("store-disc-release");
        preview.press(&[pad::A]);
        preview.shot("store-disc-releases");
        preview.press(&[pad::B, pad::B, pad::B, pad::B]);
        preview.shot("store-card");
        return;
    }
    // `FLUX_PREVIEW_ONLY=trainers` pictures a game's trainers, from its page and
    // from the store. The library needs a game called "Red Dead Redemption"
    // with title id 5454082B; with `FLUX_PREVIEW_ONLINE` its first trainer is
    // downloaded and two cheats turned on.
    if std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "trainers") {
        use flux_core::config::ThemeKind;
        use flux_core::store::{Listing, Page};
        preview.settle();
        let game = preview.app.model.games.iter().position(|game| game.name == "Red Dead Redemption").expect("the game");
        preview.app.model.overlays.push(Overlay::Page(flux_core::page::Page::new(game, false)));
        preview.shot("trainers-page");
        preview.press(&[pad::Y]);
        preview.shot("trainers-list");
        preview.press(&[pad::A]);
        preview.shot("trainers-one");
        if std::env::var_os("FLUX_PREVIEW_ONLINE").is_some() {
            preview.press(&[pad::A]);
            let started = std::time::Instant::now();
            while preview.app.model.trainers.fetching.is_some() && started.elapsed().as_secs() < 60 {
                preview.frame(0);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            preview.shot("trainers-downloaded");
            preview.press(&[pad::A]);
            preview.press(&[pad::DOWN, pad::DOWN, pad::DOWN, pad::DOWN, pad::DOWN, pad::A]);
            preview.shot("trainers-on");
            preview.press(&[pad::B, pad::B]);
            preview.shot("trainers-page-on");
            preview.press(&[pad::A]);
            preview.shot("trainers-start");
            preview.press(&[pad::A]);
        }
        preview.app.model.overlays.clear();
        preview.press(&[pad::START]);
        preview.press(&[pad::DOWN, pad::DOWN, pad::DOWN, pad::DOWN, pad::A]);
        if matches!(preview.app.model.config.theme, ThemeKind::Nxe | ThemeKind::Blades) {
            preview.press(&[pad::A]);
        }
        while preview.app.model.store.listing == Listing::Loading {
            preview.frame(0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        preview.app.model.store.turn_to(Page::Trainers);
        let wait = |preview: &mut Preview| {
            // The pictures of the tiles come one by one.
            for _ in 0..400 {
                preview.app.draw(&mut preview.list, frame_size().0, frame_size().1);
                preview.frame(0);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        wait(&mut preview);
        preview.shot("trainers-store-yours");
        preview.press(&[pad::UP, pad::RIGHT, pad::DOWN, pad::RIGHT, pad::RIGHT]);
        wait(&mut preview);
        preview.shot("trainers-store-all");
        preview.press(&[pad::A]);
        preview.shot("trainers-store-one");
        return;
    }
    // `FLUX_PREVIEW_ONLY=update` pictures the window that offers a newer Flux,
    // and the one Settings opens when there is none.
    if std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "update") {
        use flux_core::app::{MenuKind, Overlay};
        preview.settle();
        preview.app.show_made_up_update("v0.2.0");
        preview.settle();
        preview.shot("update-offer");
        preview.press(&[pad::B]);
        preview.app.model.upgrade.found = None;
        preview.app.model.upgrade.said = Some("Up to date".into());
        preview.app.model.overlays.push(Overlay::Menu { kind: MenuKind::Update, selected: 1 });
        preview.settle();
        preview.shot("update-none");
        return;
    }
    // `FLUX_PREVIEW_ONLY=coming` pictures the library while games download. With
    // `FLUX_PREVIEW_ONLINE` their covers are fetched as they would be.
    if std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "coming") {
        use flux_core::config::ThemeKind;
        use flux_core::store::{Beside, Phase};
        let titles = flux_core::archive::catalogue();
        let find = |name: &str| titles.iter().find(|title| title.name.starts_with(name) && flux_core::coming::category(title).is_some()).cloned().unwrap_or_else(|| panic!("no {name}"));
        preview.settle();
        let store = &mut preview.app.model.store;
        store.account = Some(flux_core::archive::Account { email: String::new(), name: "someone".into(), credentials: flux_core::http::Credentials::default() });
        store.pretend(find("Portal 2 ("), &hdd, Phase::Downloading, 0.62, 10.2e6);
        if let Some(active) = &mut store.active {
            active.beside = Some(Beside { unpacking: false, done: active.total / 2, total: active.total });
        }
        store.pretend_waiting(find("Fable III"), &hdd, None);
        store.pretend_waiting(find("Limbo"), &hdd, None);
        store.pretend_waiting(find("Bayonetta"), &hdd, Some("The drive is full"));
        preview.app.store_changed();
        for _ in 0..1500 {
            preview.frame(0);
            std::thread::sleep(std::time::Duration::from_millis(10));
            if !preview.app.online_work() {
                break;
            }
        }
        preview.settle();
        preview.shot("coming-home");
        match preview.app.model.config.theme {
            // Into the library of all games.
            ThemeKind::Nxe => preview.press(&[pad::RIGHT, pad::RIGHT, pad::A]),
            ThemeKind::Blades => preview.press(&[pad::RIGHT, pad::A]),
            _ => {}
        }
        let next = if std::env::var("FLUX_PREVIEW_KEYS").is_ok_and(|keys| keys == "down") { pad::DOWN } else { pad::RIGHT };
        preview.shot("coming-first");
        preview.press(&[next]);
        preview.shot("coming-waiting");
        preview.press(&[next, next]);
        preview.shot("coming-stopped");
        preview.press(&[next]);
        preview.shot("coming-here");
        let back = if next == pad::DOWN { pad::UP } else { pad::LEFT };
        preview.press(&[back, back, back, back, pad::A]);
        preview.shot("coming-page");
        preview.press(&[pad::B, next, pad::A]);
        preview.shot("coming-page-waiting");
        preview.press(&[pad::RIGHT, pad::RIGHT, pad::A]);
        preview.shot("coming-cancel");
        // Every button of it, until it is cancelled and gone.
        preview.press(&[pad::DOWN, pad::A]);
        preview.shot("coming-cancelled");
        // The first is done: the game takes its place, still the chosen one.
        let game = hdd.join("Games").join("Portal 2");
        let other = preview.app.model.games.iter().find(|game| !game.is_awaited() && game.path.starts_with(&hdd) && game.path.extension().is_some_and(|kind| kind == "xex")).expect("a game").path.clone();
        std::fs::create_dir_all(&game).expect("a folder");
        std::fs::copy(other, game.join("default.xex")).expect("a game");
        preview.press(&[back, pad::X]);
        // Signed out, so that the next in line is not really asked for.
        preview.app.model.store.account = None;
        preview.app.model.store.pretend_done(game.clone());
        for _ in 0..50 {
            preview.frame(0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        preview.shot("coming-done");
        let model = &preview.app.model;
        let landed = model.games.iter().find(|other| other.path.starts_with(&game)).expect("the game is in the library");
        assert!(landed.coming.is_none() && model.config.is_favourite(&landed.key()), "{landed:?}");
        assert!(!model.games.iter().any(|game| game.is_awaited() && game.name == "Portal 2"));
        assert!(flux_core::theme::chosen(model).is_some_and(|at| model.games[at].path == landed.path), "it is not the chosen one");
        return;
    }
    // `FLUX_PREVIEW_ONLY=page` presses the buttons in `FLUX_PREVIEW_KEYS` to
    // reach a game, then pictures its page as it opens, what its buttons lead
    // to, and as it closes.
    if std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "page") {
        let button = |name: &str| match name {
            "up" => pad::UP,
            "down" => pad::DOWN,
            "left" => pad::LEFT,
            "right" => pad::RIGHT,
            "a" => pad::A,
            "b" => pad::B,
            "x" => pad::X,
            "y" => pad::Y,
            "start" => pad::START,
            other => panic!("no button {other}"),
        };
        for _ in 0..100 {
            preview.frame(0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        while preview.app.model.downloading.is_some() {
            preview.frame(0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        preview.settle();
        let keys = std::env::var("FLUX_PREVIEW_KEYS").unwrap_or_default();
        for key in keys.split(',').filter(|key| !key.is_empty()) {
            preview.press(&[button(key)]);
        }
        preview.shot("page-before");
        // Opening: pictures part way, without waiting for it to finish.
        preview.frame(pad::Y);
        for frame in 1..=24 {
            preview.app.draw(&mut preview.list, frame_size().0, frame_size().1);
            preview.frame(0);
            if [3, 7, 11, 15, 19].contains(&frame) {
                preview.snap(&format!("page-open-{frame:02}"));
            }
        }
        preview.shot("page");
        // Rename.
        let to_rename = if preview.app.model.disc.is_some_and(|disc| disc.at == 0) { 3 } else { 2 };
        for _ in 0..to_rename {
            preview.press(&[pad::RIGHT]);
        }
        preview.press(&[pad::A]);
        preview.shot("page-rename");
        preview.press(&[pad::B, pad::RIGHT, pad::RIGHT, pad::A]);
        while preview.app.model.updates.as_ref().is_some_and(|updates| updates.offered.is_none()) {
            preview.frame(0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        preview.shot("page-updates");
        // `FLUX_PREVIEW_UPDATE` downloads the last offered and takes it into use.
        if std::env::var_os("FLUX_PREVIEW_UPDATE").is_some() {
            let offers = preview.app.model.updates.as_ref().and_then(|updates| updates.choices().iter().rposition(|(_, offer)| offer.item.is_none())).map_or(0, |at| at + 1);
            // The choice starts on "No update", with the offers under it.
            for _ in 0..offers {
                preview.press(&[pad::DOWN]);
            }
            preview.frame(pad::A);
            preview.frame(0);
            let mut pictured = false;
            while preview.app.model.download.is_some() {
                preview.app.draw(&mut preview.list, frame_size().0, frame_size().1);
                preview.frame(0);
                // Part way: in the list, and with the list closed.
                if !pictured && preview.app.model.download.as_ref().is_some_and(|d| d.fraction() > 0.25) {
                    pictured = true;
                    preview.snap("update-progress");
                    preview.frame(pad::B);
                    preview.app.draw(&mut preview.list, frame_size().0, frame_size().1);
                    preview.snap("update-progress-closed");
                    preview.frame(0);
                    preview.frame(pad::A);
                    preview.frame(0);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            preview.shot("update-downloaded");
            // Opened again, it is listed under "No update".
            preview.press(&[pad::B, pad::A, pad::DOWN, pad::A]);
            // Then another drive for what comes next.
            while preview.app.model.busy.is_some() {
                preview.frame(0);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            preview.shot("update-used");
            preview.press(&[pad::UP, pad::UP, pad::RIGHT]);
            preview.shot("update-drive");
        }
        preview.press(&[pad::B, pad::RIGHT, pad::RIGHT, pad::A]);
        preview.shot("page-delete");
        preview.press(&[pad::B]);
        preview.frame(pad::B);
        for _ in 0..4 {
            preview.app.draw(&mut preview.list, frame_size().0, frame_size().1);
            preview.frame(0);
        }
        preview.snap("page-closing");
        preview.shot("page-after");
        return;
    }
    // `FLUX_PREVIEW_ONLY=download`, with `FLUX_PREVIEW_ONLINE`, pictures the
    // fetching of game art part way through and after.
    if std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "download") {
        while preview.app.model.downloading.is_none_or(|got| got.done < 1) && (preview.app.model.scanning.is_some() || preview.app.busy()) {
            preview.frame(0);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        preview.snap("download-running");
        preview.shot("download-done");
        preview.press(&[pad::RIGHT, pad::A]);
        preview.shot("download-list");
        return;
    }
    // `FLUX_PREVIEW_ONLY=prism` takes only the Prism theme's pictures; start it
    // with `theme=prism`.
    if std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "prism") {
        preview.shot("prism-first");
        preview.press(&[pad::RIGHT]);
        preview.shot("prism-second");
        preview.press(&[pad::RIGHT, pad::X]);
        preview.shot("prism-third");
        preview.press(&[pad::RIGHT, pad::RIGHT]);
        preview.shot("prism-last");
        preview.press(&[pad::RB]);
        preview.shot("prism-next-library");
        preview.press(&[pad::LB, pad::LB]);
        preview.shot("prism-previous-library");
        preview.press(&[pad::RB, pad::LEFT, pad::LEFT, pad::Y]);
        preview.shot("prism-page");
        preview.press(&[pad::B, pad::START]);
        preview.shot("prism-menu");
        preview.press(&[pad::B]);
        preview.app.perform(flux_core::app::Action::SystemInfo);
        preview.shot("prism-system");
        preview.press(&[pad::B]);
        preview.app.perform(flux_core::app::Action::StepGameList(1));
        preview.shot("prism-list");
        preview.press(&[pad::DOWN, pad::DOWN]);
        preview.shot("prism-list-down");
        return;
    }
    // `FLUX_PREVIEW_ONLY=blades` takes only the Blades theme's pictures.
    if std::env::var("FLUX_PREVIEW_ONLY").is_ok_and(|only| only == "blades") {
        preview.shot("blades-home");
        preview.press(&[pad::DOWN]);
        preview.shot("blades-home-second");
        preview.press(&[pad::UP, pad::RIGHT]);
        preview.shot("blades-games");
        preview.press(&[pad::A]);
        preview.shot("blades-list");
        preview.press(&[pad::DOWN, pad::DOWN]);
        preview.shot("blades-list-down");
        preview.press(&[pad::B, pad::RIGHT, pad::RIGHT]);
        preview.shot("blades-files");
        preview.press(&[pad::RIGHT]);
        preview.shot("blades-system");
        return;
    }
    preview.shot("nxe-home");
    preview.press(&[pad::RIGHT]);
    preview.shot("nxe-profile");
    preview.press(&[pad::RIGHT, pad::A]);
    preview.shot("nxe-games");
    preview.press(&[pad::RIGHT, pad::X, pad::RIGHT, pad::X, pad::RIGHT]);
    preview.shot("nxe-games-scrolled");
    preview.press(&[pad::Y]);
    preview.shot("nxe-game-menu");
    preview.press(&[pad::B, pad::B, pad::RIGHT]);
    preview.shot("nxe-arcade-card");
    preview.press(&[pad::B, pad::UP, pad::UP]);
    preview.shot("nxe-settings");
    preview.press(&[pad::DOWN]);
    preview.shot("nxe-files-section");
    preview.press(&[pad::A, pad::A]);
    preview.shot("files");
    preview.press(&[pad::B, pad::B, pad::START]);
    preview.shot("menu");
    preview.press(&[pad::DOWN, pad::DOWN, pad::DOWN, pad::DOWN, pad::DOWN, pad::A]);
    preview.shot("system");
    preview.press(&[pad::B, pad::B, pad::START, pad::DOWN, pad::DOWN, pad::DOWN, pad::DOWN, pad::A, pad::DOWN, pad::A]);
    preview.press(&[pad::A]);
    preview.shot("folder-picker-drives");
    preview.press(&[pad::A]);
    preview.shot("folder-picker");
    preview.press(&[pad::X]);
    preview.shot("library-menu");
    preview.press(&[pad::DOWN, pad::A]);
    preview.shot("folder-remove");
    preview.press(&[pad::B, pad::B, pad::B]);
    preview.press(&[pad::B, pad::B, pad::START, pad::A, pad::B]);
    preview.shot("flow");
    preview.press(&[pad::RIGHT, pad::RIGHT, pad::RIGHT]);
    preview.shot("flow-scrolled");
    preview.press(&[pad::DOWN]);
    preview.shot("flow-favourites");
    preview.press(&[pad::DOWN]);
    preview.shot("flow-recent");
}
