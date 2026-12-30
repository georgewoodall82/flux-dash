# Flux

A dashboard for RGH Xbox 360s, written in Rust on a fork of
[xenon-forge](https://github.com/georgewoodall82/xenon-forge), with four themes:
**NXE**, **Coverflow**, **Blades** and **Prism**.

While it starts, Flux shows its mark in a stream of light, in the accent colour,
until it has looked through the drives and read the covers on the first screen.
The dashboard then comes in from under it.

If it stops while starting, hold the power button, then read `boot.log` beside
`flux.xex`: the last line is the last step that finished. The start before is in
`boot-previous.log`. A screen that stays plain and nearly black means the display
works and the start-up stopped after it. A splash that stays up, still moving,
means that reading the settings, pictures or drives is what stopped.

## Build

From this folder, on Linux x86_64 (Buck2 downloads the compiler itself):

```bash
xenon-forge/bin/buck2 build -m release //console:flux --show-output
```

The output line names `flux.xex`. Always build with `-m release`; debug builds
are far too slow.

Leave `rewrite = False` in `console/BUCK`: with it on, the program hangs in
Xenia before the first frame.

## Install

1. Make a folder on the console, for example `Hdd1:\Apps\Flux\`.
2. Copy `flux.xex` into it and rename it to `default.xex`.
3. Start it from XeXMenu, Aurora or Freestyle.
4. Once you are happy with it, you can set it as the default title in
   DashLaunch.

Settings, favourites and recently played games are saved to `flux.ini` in the
same folder.

## The picture scaler

The console only shows a title's picture once the title has set up the display
scaler, and the numbers that takes are computed by Microsoft's graphics
library. `console/src/scaler_data.rs` holds them for 1920x1080 and 1280x720
outputs, made by running that routine out of a console's `dash.xex`. It is
here so that the dashboard builds as it stands. To make it again:

    python3 -I tools/gen_scaler.py dash.pe dash.s

`dash.pe` is the unpacked image and `dash.s` its disassembly. On any other
output mode the dashboard uses whatever screen the last program left, which may
show nothing.

## First start

The first time it runs, Flux offers to set the console up. B skips it, and
**Settings, Set up this console** brings it back.

- **Start with Flux:** makes Flux what the console starts with, and what you
  come back to from a game, by setting `Default` in DashLaunch's `launch.ini`
  (the old file is kept as `launch.ini.flux.bak`). If another dashboard was the
  default, holding X as the console starts still opens it, unless X already did
  something. Choosing not to, later, puts the old one back. The Power menu's
  **Xbox Dashboard** then opens Microsoft's own. It needs DashLaunch.
- **Original Xbox partition:** made on the hard drive only where there is none.
  What is formatted already is never touched.
- **Original Xbox emulator:** the community's Hacked Xefu Pack, fetched from
  ConsoleMods (40 MB). Emulator files it writes over are kept in the
  `emulator-before` folder beside Flux. On a new partition that needs a restart
  first, it is finished at the next start.
- **Indie games update:** the one indie games will not start without, from
  XboxUnity (28 MB).

Only what is missing is offered. You can leave the screen while it works.

## Where games go

The hard drive, three USB drives and the memory unit are scanned for these
folders at their root:

| Folder | Shown as |
| --- | --- |
| `Games`, `Xbox360` | Sorted by what each game is |
| `Arcade`, `XBLA` | Arcade |
| `Originals`, `Xbox1` | Xbox Originals |
| `Homebrew`, `Apps`, `Applications` | Homebrew |
| `Emulators`, `Emu` | Emulators |
| `Content\0000000000000000` | Installed packages (Games on Demand, games installed from disc, Arcade, Originals) |

Each extracted game has its own folder holding `default.xex` or `default.xbe`.
A game on several discs can instead hold them in `disk1`, `disk2` and so on,
as DashLaunch looks for them.

**Games on several discs** show as one game. Pressing A asks which disc to
start, with the last one played ready. Deleting the game deletes every disc,
and whatever its install disc added. The discs must be on the same drive.

For a game to change discs by itself, DashLaunch's `autoswap` has to be on. If
it is off, Flux asks once whether to turn it on for you. Saying yes turns it on
each time you start such a game; `launch.ini` is not edited. Settings, Library,
**Changing discs** changes your answer.
A `Library` folder beside the dashboard is scanned the same way. To scan
another folder on every drive, add a line such as `scan=MyGames` to
`flux.ini`.

**Covers:** put `cover.jpg`, `cover.png`, `folder.jpg` or `folder.png` in a
game's folder, or a picture named after the title ID or the game in a `Covers`
folder beside the dashboard. Aurora's `.asset` covers are not read.

**Choosing a cover:** **Cover** on a game's page shows the front of every cover
XboxUnity has for it: official ones first, then by rating, then the oldest. A
takes one, which is saved in `Covers/Chosen` for that game alone and is used
ahead of any other; X goes back to the usual one. It helps where two releases
share a title ID, as Red Dead Redemption and Undead Nightmare do.

**Downloads:** at each start Flux fetches what any Xbox game is missing, with a
card at the top of the screen showing how many are done and left. Covers go into
that `Covers` folder, named after the title ID. First every game with no cover
gets the small front from Microsoft's store, so the library has its art within
moments. Then, three titles at a time, come the whole wraps (back, spine and
front) from [XboxUnity](https://xboxunity.net), which take the fronts' place.
A game's editions share a title ID, so the store's picture, which is kept in
`Covers/Fronts`, picks the wrap: the first whose front looks like it. A wrap
fetched by an earlier version of Flux that shows another edition is changed for
one that does, at the first start with a network. When XboxUnity has none or does not answer, the front stays, and XboxUnity is tried
again at a later start. The picture, developer and description shown by the
game list come from Microsoft's store servers and go into a `Details` folder.

What neither has of an Xbox 360 or arcade game comes from the
[LaunchBox Games Database](https://gamesdb.launchbox-app.com): the front of the
box, a wide picture, the description, rating (from that site's users), date,
genre and makers. The game is known by its name or its title ID, so one in a
badly named folder is still found.

What is downloaded is shown at once and written to the drive afterwards, one
file at a time, as USB drives can take seconds over each. The card stays while
files are still being written, and says so when Flux is on a USB drive. A game
started or a console switched off before then loses nothing but those files,
which are downloaded again next time.

This sends the title IDs of your games to those two services (LaunchBox's
server is only asked for pictures, by their file names); turn it off under
Settings, Library, **Download game art**. **Scan drives again** looks once more
for covers that were not found. Homebrew and emulators keep a blank case.

**FTP server:** off until turned on under Settings, FTP server, which also shows
the address to connect to. The username is `xboxftp` and the password is
`xboxftp` until changed there. The drives appear as `Hdd1`, `Usb0` and so on.
Files are stored byte for byte. An upload takes its file's place only once all
of it has arrived, so a cut or cancelled one leaves the old file alone; for the
same reason uploads cannot be resumed (downloads can). Set the client to plain
FTP, not FTPS or SFTP. Games cannot be started while a file is being moved.
Cancelling an upload by closing the data connection alone looks to any FTP
server like the end of the file, unless the client says how long it is first.

**From another machine:** Flux does what a file called `remote.txt` in its own
folder says, sent over FTP, and then deletes it: `status`, `restart` (start
`flux.xex` anew, as after sending a new one), `download <file name in the
Archive's list>` and `stop <file name>`, one to a line. It downloads only when
nothing else is downloading. From the first of them on, `remote-status.txt` says
how things go.

**Disc drive:** the game in the drive is shown by name in every theme and can
be started from there: in place of the tray card under NXE, on the Play button
under Blades, at the top of the screen under Coverflow and Prism, and in the Start
menu. That last one is a small disc with the game's art on it, which comes down
spinning when you put a disc in. A game that is installed as well is listed once; its entry starts the
installed copy and the Play button starts the disc. The name of a game that is
not installed comes from the disc, or from Microsoft's store.

**Game pages:** Y on a game opens its page: its case spins round out of the
shelf (not from the list layout), with the maker, genre, release date, star
rating and description from the store, and buttons to play it, make it a
favourite, rename it, hide it, delete it, choose its title update, or get its
[trainers](#trainers) (Y again). Hidden
games come back from Settings, Library, Hidden games. Delete removes the game's
own folder or package after asking, and refuses one it cannot tell apart from
other things.

**Title updates:** the page lists the updates already on the console and those
that can be had, from XboxUnity and the Internet Archive in one list, newest
first, with a progress bar while one downloads; A on it stops it. Where XboxUnity has a version
for your edition of the game, the Archive's of that version are left out. The
Archive's say which region and languages each is for and need you to be signed
in (Start in the Marketplace). One of theirs that turns out to be for another release of the game is not kept. "Download to" at the top of the list picks the drive they wait on:
the hard drive unless you choose otherwise, so that taking one into use does
not mean copying it from another drive. They wait in a `TitleUpdates` folder on
that drive, or beside the dashboard; choosing one moves it to where the console
looks (`Cache` or `Content\…\000B0000` on the hard drive) and moves any other
back. X on one that is
on the console deletes it, after asking.

Each cover and picture is scaled and compressed once, as soon as Flux has it, and saved
in a `Cache` folder beside the dashboard. Later starts read those, so a large
library fills in about as fast as the drive can be read. The folder is safe to
delete; it is made again.

Games are shown as **3D** cases or **Flat** fronts, under Settings, Appearance,
**Game boxes**.

"Smooth edges", under Appearance, is how many samples the console takes of each
pixel: 4x (the default), 2x or off. It has no effect in Xenia or the preview.

"Game list", under Appearance, picks how a library is laid out, for the theme
in use. **A** or **Right** goes to the next, **Left** to the one before.

| Name | What it looks like |
| --- | --- |
| Coverflow | A line of covers with the chosen one in the middle (the default) |
| NXE | The NXE's row, receding to the right of the chosen one |
| Aisle | Spines running off into the distance, the chosen game out in front |
| Carousel | Fronts round a curve, the chosen one largest |
| Lineup | Fronts in a straight line, the chosen one larger |
| Bookshelf | Spines side by side, the chosen game out in front |

The last four go round: past the last game comes the first again.

## The NXE theme

Four sections, stacked as on the console: **My Xbox** at the bottom, with
**Marketplace**, **Files** and **System Settings** above it. My Xbox holds cards for the tray,
your profile, each game library (Xbox 360, Arcade, Originals, Homebrew,
Emulators, Favourites, Recently Played), the disc, the file manager, Coverflow
and settings. A opens a library; B returns.

The profile card shows your gamertag, gamerscore and gamer picture, or signs
you in. Your Xbox avatar stands on that card and moves with it; with nobody
signed in, or for a profile without one, a blank figure stands there.

## Blades

A third theme, made to look like the console's first dashboard: a bowed strip
with a tab to each of Marketplace, Home, Games, Apps, Files and System, stacked
at the sides of a coloured panel. It starts on Home. Left and right slide the strips across one another, up and
down choose from the open one, and A opens it; a library of games opens inside
the panel. Each blade has its own colour (orange, blue, green, orange, purple,
slate);
choosing a colour under Appearance paints every blade with it.

## Prism

Flux's own theme. The chosen game's picture from the store fills the screen,
with its maker, name, rating, genre, year and description over it and the covers
along the foot, every one the same shape. Flux finds the banner across the top of
a cover in the picture itself and trims it off; a cover with none is shown whole.
Where Flux fetched the cover, Prism shows the store's own picture of the front,
which is framed evenly, as a scan of a case may not be.
The whole interface takes its colour from the cover, menus and
game pages included; choosing a colour under Appearance fixes it instead. A game
with no picture gets its cover, large, in its own light.

| Buttons | |
| --- | --- |
| Left / right | Move along the covers |
| LB / RB, or up / down | Change library (empty ones are left out) |
| LT / RT | Back or on 8 |
| A / Y / X | Play, details, favourite |
| B | Back to the first game, then to All |

"Game list", under Appearance, switches between **Posters** and **List**. In the
list, up and down move and left and right change library.

Here and in Coverflow, All leaves out homebrew and emulators, which have
their own libraries.

The pictures need **Download game art** to have been on. Each is made ready for
the screen once and kept in the `Cache` folder.

## The game list

"List", under Appearance, Game list, works in every theme and is what Blades
starts with: names down the left, and on the right a picture from the chosen
game with its description. Up and down move through it; in Coverflow, left and
right then change library.

The picture, developer and description are fetched along with the covers (see
**Downloads** above).

## Card pictures

The cards use FreeStyle Dash 3's icons and the console's own blank avatar
figure. Copy the `icons` folder beside `flux.xex`; without it the cards draw
plain icons of their own.

## Sounds

The dashboard makes the NXE's sounds as you move about, and Blades those of
the console's first dashboard. Copy the `sounds` folder beside `flux.xex`;
"Sound effects" under Appearance turns them off.

## Files that are not this project's

These are here for development only. Take them out, and out of the history,
before publishing the repository:

- `console/src/scaler_data.rs`: numbers computed by Microsoft's code.
- `icons`: from a FreeStyle Dash 3 skin.
- `sounds`: from the NXE dashboard, `btn_focus` and `coverflow` from
  FreeStyle Dash 3, and `sounds/blades` from the Blades dashboard.

## Your avatar

The avatar of the signed-in profile and its idle animation are loaded through
the console's avatar system, on a core of its own. The graphics chip then draws
it live: the dashboard only works out where the joints are, and the chip moves
and lights the vertices and fills the figure into a picture of twice the size
it is shown at. It stands, and now and then does one of the console's idle
moves. It holds still while it is off the screen, and once the dashboard is
left alone ("Rest when idle"). Its face does not move. `boot.log` says how long loading took.

Of the features drawn over the face, only eyebrows, eyes and mouth are
handled: facial hair, face paint and the like are left out. It has been tried
with one avatar. The `ABadAvatar` profile's is never loaded, as loading it is
how that exploit runs.

## Where games are found

The `Games`, `Arcade`, `Homebrew`, `Emulators` and similar folders at the top
of each drive, and `Content\0000000000000000`, are searched without being
asked. For anything else: Start, Settings, Library, **Add a game folder**,
highlight the folder and press X. Up to eight can be added.

A chosen folder is searched five levels down, both for folders holding
`default.xex` or `default.xbe` and for packages (Games on Demand, games installed from disc, Arcade). A
folder named like one of the usual ones, such as `Emulators`, is sorted the
same way. `boot.log` lists what was found.

## Marketplace

One store for everything that can be had: games, add-ons and homebrew. In NXE it
is the channel above My Xbox, one press up, and in Blades the orange blade left
of Home; in Prism and Coverflow, Start then **Marketplace** opens it. (Start then
Marketplace goes to the tab in NXE and Blades.)

Along the top are its pages, which LB and RB move between:

| Page | What is on it |
| --- | --- |
| Home | Featured games, add-ons for the games you have, what is popular, series and publishers, top rated, hidden gems and more, a row at a time. The featured games change daily |
| Games | Every Xbox 360 disc game, by genre |
| Arcade | Xbox LIVE Arcade games, by genre |
| Indie | Xbox LIVE Indie Games, by genre |
| Add-ons | The games that have add-ons or title updates, yours first |
| Trainers | The games there are [trainers](#trainers) for, yours first |
| Homebrew | Emulators, apps, homebrew games, dashboards and plugins from [ConsoleMods.org](https://consolemods.org) |

Games are shown as tiles with the box's banner down the side. Choosing one opens
its page: what it is, who made it, how players rated it, screenshots (A to fill
the screen), games like it, and buttons to **Get** it, to see its **Add-ons**, or
to **Play** it if it is on the console. A game's page in your own library has an
**Add-ons** button too, which opens them in the store.

Y searches everything by name. What is found is a grid of tiles too: games,
homebrew, and add-ons over their game's picture, with chips to keep to one kind.
A game opens its page. An add-on or homebrew package has none, so A asks about
downloading it.

Games and add-ons come from the Internet Archive. Ratings, genres and dates are
part of Flux, so the pages open at once; pictures and descriptions come from
Microsoft's store servers as you look, if **Download game art** is on, and are
kept in the `Store` and `Details` folders beside `flux.xex`. What Microsoft has
nothing of comes from the
[LaunchBox Games Database](https://gamesdb.launchbox-app.com) instead: the box,
wide picture, screenshots, description, rating (from that site's users), date
and makers. Some games, many of them Japanese or very obscure, have nothing in
either.

The store is laid out alike in every theme and takes each one's colours: NXE's
orange room and dark slate, the Blades' orange pages, and the dark screens of
Prism and Coverflow. A colour chosen under Appearance repaints it too. The
download under way is shown in the corner.

| | |
| --- | --- |
| D-pad or stick | Move about. Up from the top of a grid reaches the genres |
| A | Open a game or a row's card; on its page, **Get**, then A again to download (for a disc game, the screen below) |
| B | Back, then to Home, then close |
| LB / RB | The next page of the store |
| Y | Search everything by name |
| X | In a grid, change the order: most popular, top rated, newest or by name. In a list or before a download, choose the drive |
| LT / RT | Jump down a grid or list; held, it gathers speed |
| Start | Sign in, or sign out |
| Back | Stop the download and clear what waits, after asking; what it had got is deleted |

### Games and add-ons

These are two Xbox 360 collections kept on the Internet Archive: the digital one
(`microsoft_xbox360_digital_part1` to `part7`: Arcade titles, Indie games, some
eleven thousand add-ons and title updates, and more) and some three thousand
disc images (`microsoft_xbox360_a_part1` and so on, by letter). The list is part
of Flux, so it opens without fetching anything. The Archive keeps these behind
an account, so Flux asks you to sign in the first time you download something.

Add-ons and title updates go into the `Content` folder, where the game finds
them. For an add-on to unlock, DashLaunch's `contpatch` may need to be on.

Nothing is downloaded until you say so. **Get** first shows what it takes, on a
page like the game's own: how big the download is, how much it leaves on the
drive, how much must be free while it installs, and a bar of the drive with all
of that on it. X there picks another drive. If there is not room, it says how
much more is needed.

A download is fetched over several connections at once, as download managers do:
as many as the console's network port can keep up with, 24 to begin with and up
to 60 from a slow server. It comes from two of the Archive's servers where both
have it.
It shows a bar with how much has come, how fast and how long is left.
Several can wait in a line, and the bar stays in the corner when you leave the
screen. A download cut off half way, by the network or the power, carries on
from where it got to the next time. What was downloading
or waiting is remembered too: a few seconds after Flux next starts, after a game
or a restart, it carries on. A download that failed is tried again then. Back
stops all of them and deletes what they had got.

**In your library while it downloads.** A game is listed from the moment you ask
for it, before the games that are here, in every theme and layout. Its cover is
dark and fills from the foot as the game arrives, with a bar under the name for
how much has come, how fast and how long is left. Those in line show a clock,
one that failed says why, and the discs of one game are one entry. Its cover,
description and picture are fetched at once, if **Download game art** is on.

It cannot be played yet, so A opens its page, which has buttons to stop it,
download it next, try again or sign in. You can make it a favourite meanwhile.
When it is done it becomes a normal game where it belongs in the list, with no
new scan of your drives. A few obscure titles are not known by their ID until
part of the disc is here, and get their cover then. A disc that is still coming
for a game already here is shown on that game, which stays playable.

The zip is unpacked as it comes and never written to the drive, so a title is
ready moments after the last of it arrives, in the `Content` folder of the chosen
drive. Titles installed from here are marked for as long as they are still on the
console, so a game you delete can be downloaded again. There must be room for
what is installed, and for what other downloads in line are still to take.

### Disc games

Each game is one tile, however many releases and discs it has. Press **Get** and
then A again: Flux picks the release and the discs, and does whatever each disc
needs.

That screen has:

- **Release**: the region or edition. Left and right step through them; A opens
  the list with languages and sizes. Flux starts with the most complete English
  one, and remembers the region you pick.
- **The discs**, each with a tick. Untick any you do not want yet, such as the
  later chapters of a long game, or its multiplayer disc, and come back for them
  another day. An install disc the game cannot run without stays ticked.
- **Install as**: Games on Demand or a folder (below).
- The drive, what all of it takes, and the download button. Start downloads
  from anywhere on it.

| Kind of disc | What Flux does |
| --- | --- |
| Install disc and play disc (GTA V, Watch Dogs) | Copies the install disc's files to the drive's `Content`, then installs the play disc as the game |
| Story across several discs (Lost Odyssey, Blue Dragon) | Installs each as a disc of one game |
| Campaign and multiplayer (Assassin's Creed III) | The same, and the multiplayer disc is named so |
| Add-on or bonus content (Halo 4, Game of the Year editions) | Adds what the disc holds to the game |
| Extras (soundtracks, making-of discs) | Listed, but not ticked |

A disc is 6 to 8 GB to download and about as much installed. Several discs
wait in line and install one at a time. An install disc is not converted: what
it installs is written straight from the download to where it goes.

A disc is converted while it downloads, so there is little left to wait for once
it has. The progress bar shows both: what has downloaded, and filling it from
behind, how much of that has been converted (or, for an install disc, unpacked).
Flux keeps its place as it goes. After a power cut it carries on from there, and
at most the last 128 MB is fetched again.

Many discs are filled up with padding. Once everything the disc uses has come,
Flux stops downloading, so a small game can take much less than the size shown.

The two ways of installing are:

- **Games on Demand** (the one to choose): the image is turned into the kind of
  package the console installs itself, trimmed of the padding at its end, and
  put in the `Content` folder. The image is never written out first.
- **Folder**: the disc's files go into `Games/<name>`, with its
  `default.xex`. It needs writing twice, so it takes longer. A disc with file
  names longer than 42 characters cannot be extracted.

Flux wants room for the most a disc can hold: a little over 8 GB free, or twice
that for a folder.

The conversion is that of
[iso2god-next](https://github.com/georgewoodall82/iso2god-next), and gives the
same files.

The console starts Indie games with its
own Indie launcher, and only from the hard drive, so download them there. If one
will not start, turn on `contpatch` and `fakelive` in DashLaunch.

Signing in uses the on-screen keyboard, which has a **Marks** key for symbols
and shows the password as dots (RB shows it). The email and password are sent
once, over HTTPS, to the Archive. **The password is never saved.** Only the
Archive's session cookies are kept, in `archive-account.txt` beside `flux.xex`;
delete the file or choose Sign out to forget them.

The Archive is reached over HTTPS, which checks its certificate against the
console's clock: if the date on the console is wrong, the sign-in fails and
says so. `boot.log` records each sign-in and download, and how long the list took
to open.

### Homebrew

The lists are those of the Aurora script "Homebrew Store", by Derf, Cheato and
Eduardo Henrique. They are fetched afresh each time you open the page, so what
is new shows at once, and anything installed from here whose list now names
another version is marked **Update** and gathered under **Updates**.
No account is needed.

Choosing an entry shows what it is and where it will go: `Apps`, `Homebrew`,
`Emulators`, `Games` or `Content`, on the drive you pick with X. What the lists
keep for a USB drive is only offered one. It is downloaded, unpacked from its
`.7z` files to one side and then moved into place, so an update leaves your
settings and saves beside the program, and one that fails or is stopped leaves
what you had. Aurora's own scripts and plugins folders, and the backwards
compatibility partition, have no place in Flux, so those entries are left out.

A folder in `Apps`, `Homebrew` or `Emulators` with no `default.xex` is listed
by its only `.xex`, or by the one named like the folder.

ConsoleMods puts a browser check in front of its files. Flux says it is Flux,
and adds the words the Homebrew Store's authors were given to let a console
through (`Xbox Live Client`); it says so to no other site.

### Trainers

Cheats for a game, from the community's
[trainer pack for Aurora](https://github.com/StonedModder/Aurora-JTAG-RGH-Trainer-Pack-Repository).
Y on a game's page, or its **Trainers** button, lists those for it, and the
Marketplace's **Trainers** page lists every game that has some. Each says what
cheats it has, and which title update it was made for, before anything is
downloaded. Turning a cheat on downloads the trainer, if it is not here, and
remembers the choice for that game; A again turns it off, and X deletes the
file. A download is kept only if it is the very file Flux's list was made from.

A game with cheats on says so on its page, and starting it asks first: with the
trainer, or without. Flux says if the trainer was made for another copy of the
game, or another title update than the one in use, and offers the game's updates;
you can try it all the same.

**In the game, press the Guide button and choose Trainer**, on the Home tab
under Xbox Home. It opens a page of its own with a checkbox for each of the
trainer's cheats: A ticks or clears one, and B goes back. A long list scrolls,
and goes round at either end. The button is there only while a trainer is
running; on a Home tab signed in to Xbox LIVE it takes the place of the Beacons
button.

It can be turned off in **Settings → Trainer menu in the Guide** or in a
trainer's own window. To start a game with nothing on and turn cheats on as you
play, choose **Load it with every cheat off**. A trainer may also have a menu of
its own, often on Back and Start.

Trainers need DashLaunch, which loads them. One you have yourself goes in
`Trainers/<title id>/` beside `flux.xex`.

## Controls

| | NXE | Coverflow |
| --- | --- | --- |
| Left / right | Move along the row | Move along the covers |
| Up / down | Change section | Change list |
| A | Select, open or play | Play |
| B | Close a library; back to My Xbox | Back to the first cover, then All Games |
| Y | Game details; eject on the disc card | Game details |
| X | Favourite | Favourite |
| LB / RB | Jump 5 | Jump 8 |
| LT / RT | First / last | First / last |
| Start | Menu | Menu |
| Back | | Open or close the tray |

The left stick works like the D-pad. Switch theme from the Start menu.

In Blades, left and right change panel and up and down choose from it; B goes
back to Home. In an open library LB and RB jump, B closes it, and Y and X do as
above.

## Drawing on the console

`console/src/presenter.rs` checks that each frame reached memory before showing
it, and draws it again if not. `boot.log` then says "a frame took 2 attempts"
or more. On a retail console two frames in three were once lost, and games
started afterwards froze, because the renderer copied each picture out with its
drawing program still loaded. Xenia does not run that copy program, so changes
to the copy step need testing on a console.

The console's own menus (the guide, sign-in) are drawn when a frame is flipped,
into a smaller picture of the system's, and the screen is scaled for that
picture's size. A picture newly handed over still shows the last menu, so the
dashboard stays on screen until it has been drawn again. Only 852x480 is known,
seen on a 1080p console.

## Running cool

The screen is redrawn only when something changes, so it sits still until you
press something. The last picture is still sent four times a second, so that the
console's menus have something to be drawn onto. How much this lowers your
console's temperature has not been measured.

## Not done yet

- Renaming in the file manager.
- Summer time: the clock uses the console's time zone only.
- Blinking and other movement of the avatar's face, and the face layers listed
  above.

## Development

```bash
cargo test -p flux-core
```

Screenshots on the PC, without a console or emulator:

```bash
python3 tools/fake_library.py preview/out/library
```

```bash
cargo run -p flux-preview --release -- preview/out/library preview/out/shots
```

In Xenia (the copy in `tools/`, on a hidden display). Put the `.xex` in a
folder with a `Library` beside it; the numbers are seconds, and
`@6:Down,a` presses keys:

```bash
tools/run-xenia.sh preview/out/xenia-title/default.xex preview/out/xenia-run @6:Down,a 12 -- --readback_resolve=full
```

`--readback_resolve=full` lets the program see what the graphics chip drew.
Without it every frame looks lost and is drawn four times.

Xenia on Linux cannot start a game whose path has folders in it, because it
keeps the backslashes, so launching has to be checked on a console.

`tools/gen_assets.py` rebuilds the fonts and icons in `core/assets/`.
