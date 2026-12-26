//! Renders the dashboard on the host with the software rasterizer, over a
//! made-up library: `flux-preview <library dir> <out dir>`.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use flux_core::input::{PadState, pad};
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

    fn set_tray(&mut self, _open: bool) -> Result<(), String> {
        Ok(())
    }

    fn disc_root(&self) -> Option<PathBuf> {
        None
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

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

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
            self.app.draw(&mut self.list, WIDTH, HEIGHT);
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
        self.app.draw(&mut self.list, WIDTH, HEIGHT);
        let mut target = RenderTarget::new(&mut self.pixels, WIDTH, HEIGHT, WIDTH).expect("target layout");
        self.renderer.render(&self.list, &mut target);
        let mut ppm = format!("P6\n{WIDTH} {HEIGHT}\n255\n").into_bytes();
        ppm.extend(self.pixels.iter().flat_map(|p| [p.red(), p.green(), p.blue()]));
        std::fs::write(self.out.join(format!("{name}.ppm")), ppm).expect("write a screenshot");
        let triangles: usize = self.list.commands().iter().map(|c| c.triangles().len()).sum();
        println!("{name}: {} commands, {triangles} triangles", self.list.commands().len());
    }
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let root = PathBuf::from(args.next().expect("library directory"));
    let out = PathBuf::from(args.next().expect("output directory"));
    std::fs::create_dir_all(&out).expect("output directory");
    let _ = std::fs::remove_file(root.join("home").join("flux.ini"));
    std::fs::create_dir_all(root.join("home")).expect("home directory");
    // Settings to start with, such as `boxes=flat`.
    if let Some(settings) = std::env::var_os("FLUX_PREVIEW_INI") {
        std::fs::write(root.join("home").join("flux.ini"), settings.into_encoded_bytes()).expect("settings");
    }

    let mut renderer = SoftwareRenderer::new();
    let app = App::new(Host { root, avatar: None }, &mut renderer);
    let size = NonZeroU32::new(WIDTH * HEIGHT).expect("pixels").get() as usize;
    let mut preview = Preview { app, renderer, list: DrawList::new(), pixels: vec![Rgba8::default(); size], out };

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
