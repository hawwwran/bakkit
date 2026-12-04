# ADR 0012: The desktop window

Status: accepted (M6)

## Context

M5 left an agent that runs without a window and is driven from a terminal.
The plan (sections 10 and 15, DESIGN.md) asks for a window through which
everything is done without a terminal: setting a device up, choosing
folders, seeing what is protected and what is not, restoring, reviewing
pending deletions, closing the account. Closing the window must not stop
the backup; Quit must.

## Decision

### 1. One process, and what runs in it

`bakkit-desktop` is the agent and the window in one process.

| Thread | What it does |
|---|---|
| agent (`Service`, ADR 0011) | rounds of backup work |
| socket | answers `bakkit agent ...` and the second start of the application |
| presence | the tray item and the notifications (section 7), once a second |
| main | waits; once a window is asked for, the Iced event loop, until Quit |
| workers | one per thing the window asks of the agent, the server or the disk |

Started without arguments the window opens at once. Started with
`--background` (what autostart will use) no window opens and no display is
touched until somebody asks for the window: a second start of the
application, or an entry of the tray's menu. A session without a display
keeps the agent and says once why no window came.

The window is three pure pieces and one that is not:

- `view(&Model)` draws. It holds no state and asks nothing.
- `Session::update(Input) -> Vec<Effect>` is every rule of the window's
  behaviour: what a press does, what an answer changes, when the server is
  asked again. It touches nothing outside itself, so it is tested as a
  function.
- `effects::perform(&Backend, Effect)` carries one effect out and returns
  the answer as the next input. It blocks, and so runs on a worker thread,
  never on the thread that draws.
- `app` is Iced's event loop around the three.

The window reads the agent's state twice a second from the service
(`Service::status`, which never waits for the agent).

A window that crashes does not take the backups with it: the agent's
thread goes on, and the process says that it has to be started again for
a window. An event loop can be made once per process, which is why it is
not simply started again.

### 2. Closing, quitting, one instance

Closing the window destroys the window and nothing else. The first time it
happens, the window says so before it goes: "Bakkit keeps backing up in the
background", with "Keep running" and "Quit Bakkit". This is shown inside
the window because a session without a tray host has no other place for
it. Quit exists in three places: that notice, Settings, and the tray's menu.
It ends the agent after the file it is reading (ADR 0011, section 2) and
then the process.

A second start does not become a second agent (ADR 0011): it asks the
first to show its window and ends with success.

### 3. What the window does itself and what it asks the agent

| Action | Who | Needs |
|---|---|---|
| state, folders, issues, pause, resume, back up now | agent, through the service | nothing |
| set a device up (claim, recover access) | window, with the agent stopped for the moment | keyring; recovery words to recover |
| capacity, policy, pending counts, activity | window, own session with the device key | keyring |
| browse and restore | window, own read session with the device key | keyring |
| remove a version, recall, release a hold | window | recovery words, each time |
| close the account, cancel a closure | window | recovery words, each time |
| read and restore when the device's key is refused (a closure is pending) | window, read session with what the words open | recovery words, once per run |

The device has no key for the removals and the closure (ADR 0011, section
4), so the window asks for the recovery words when one of them is
confirmed, uses them for that request and forgets them. Reading with the
words keeps the read key and the two data keys until the process ends,
and drops the management key with the words. A copied state directory, or
a window left open, cannot remove anything.

Setting up replaces the vault and the account record. The agent has both
open, so the window stops the service, sets up, and starts it again.

The window's own sessions open the device's keys, which asks the keyring.
It reads the account only once the agent's status says the agent has its
keys (`keys_open`): before that the question would be a second prompt
next to the agent's, and with a keyring that stays locked one more every
minute. After an owner's operation the window sends the agent
`check-account`, so that the tray and the headline, which follow the
agent, do not lag a quarter of an hour behind the window. A read that was
on its way when something was changed is thrown away and made again.

### 4. What the screens say

The rules of DESIGN.md that are decisions about truth and not about looks
are carried by one module (`facts`), which turns the agent's status and
the server's lifecycle answer into the sentences the screens show, and is
tested without a window:

- "Your files are backed up" needs: state IDLE_PROTECTED, at least one
  folder, every folder available and scanned, nothing queued, nothing in
  the spool, and a commit on record. Anything else names what is missing.
- A problem outranks success: the headline follows the agent's state, and
  an issue of a problem kind keeps its banner until the agent settles it.
  Dismissing is for notices only.
- Pending deletion and closure are banners on every screen. They do not
  replace the backup's state, except closure, which stops backups.
- Times come from the server (Unix seconds) and are shown in the local
  zone with the UTC time beside them; "may be removed after" is never
  worded as "removed".
- Capacity shows stored, reserved and free of the quota, with pending and
  held bytes named as parts of "stored", never added on top.

### 5. Looks

Tokens, type sizes and spacing are DESIGN.md's, in one module (`theme`).
The contrast of every text and boundary pair in use is computed by a test
against the numbers DESIGN.md asks for. Light and dark follow the desktop,
with a manual override. Status is always an icon and words; colour is
never the only carrier.

Below 900 logical pixels of width the sidebar becomes a row of tabs above
the content, and every screen scrolls: that is what keeps the primary
action reachable at 820x600 and at 200 percent scale, where a 1100 pixel
window is 550 logical pixels wide.

Strings live in one table with an English and a Czech column. The 24
recovery words are never translated.

### 6. Keyboard

Iced's own buttons and checkboxes take no keyboard focus. The window's
controls are wrapped (`control`): every button, tab, row and tick box is a
stop for Tab and Shift+Tab, in reading order, with a visible ring, and is
pressed with Enter or Space. Past the last stop the focus goes to the
first. The control that receives the focus is scrolled into sight. While
a dialog is open, the screen below it takes neither focus nor keys, and
Escape is the dialog's Cancel. A mouse press takes the ring away: the
ring says where the keyboard is.

What this does not give is a screen reader: Iced 0.14 exposes no
accessibility tree, so a screen reader finds a window without content.
Gate G9 stays open and is the owner's decision (DESIGN.md names a native
GTK4 window as the way out); nothing here pretends otherwise.

### 7. Tray and notifications

Both are made of the agent's status alone (`presence`), by the rules that
make the window's headline, so they hold without a window and cannot say
something else than the window does.

The tray item is a StatusNotifierItem. Its icon is one of seven symbolic
derivatives of the approved icon (`assets/tray`): the basket with its
documents and shield, alone when everything is backed up, with a badge in
its lower right corner for backing up (arrow), paused (bars), attention
(triangle), a problem (disc), server not reachable (cross), and an empty
basket while there is nothing to back up yet. One colour, which the panel
replaces with its own; the badge takes a fifth of the icon's area, under
the third DESIGN.md allows. The icons are found by name. A package
installs them into the icon theme; a program that was not installed
writes them below its state directory and names that directory as the
item's `IconThemePath`. Their names start with the application ID, which
is what lets them out of a Flatpak sandbox.

The menu: the status in words (not an entry to press), Open Bakkit, then
what the state allows (Back up now and Pause backups, or Resume; Set up;
Connect again; for a pending closure only the way to review it), Review
pending deletion while versions wait to be removed, and Quit Bakkit. An
entry that leads somewhere opens the window at that place. Quit in the
menu quits; the explanation of what Quit means is given at the window's
first close and in Settings.

A session without a tray host is a supported situation and not an error:
the item is offered, and taken when a host appears (at login the host may
be the later of the two). Nothing is installed to make a tray appear.

Notifications go through the Notification portal, one per subject:

| Subject | Told after it held for | Priority |
|---|---|---|
| access revoked, closure pending, damage found | at once | high |
| storage full, a failure the agent cannot get past | 30 s | high |
| locked (no keyring) | 30 s | normal |
| not everything is backed up (a folder away, a file unreadable) | 10 min | normal |
| versions missed while offline | at once | normal |
| versions waiting to be removed | at once | normal |

A subject is told once while it lasts, taken back when it is no longer
true, and not told again within six hours when it comes and goes. Work in
progress, a pause and a server that cannot be reached for a while are not
told: the tray shows them. Versions waiting to be removed are one notice
however many follow, because routine retention and a removal somebody
asked for look the same in the agent's status; the banner and the Pending
deletion list in the window tell them apart. The tray's icon does not
change for them either, or it would carry a badge for as long as
retention has anything to do.

A notification is a hint. What it says stays on the window's screens
until it is no longer true, and a desktop that drops it loses nothing.

### 8. Icon exports and the launcher

`scripts/export-icons` makes the PNGs at 1024, 512, 256, 128, 64 and 32
pixels from the approved icon and nothing else: the whole square scaled,
no crop, no metadata, so the same input gives the same bytes, and
`--check` proves that the committed files are what it makes. The tool and
its version are recorded in `assets/README.md`.

`packaging/linux/com.hawwwran.bakkit.desktop` is the launcher's entry.
The window carries the application ID as its Wayland `app_id` and its X11
class, which is how a desktop finds the entry and its icon; on X11 the
window also carries the 64 pixel export.

## Consequences and limits

- A window that is closed costs no memory for drawing; the event loop
  stays.
- With the window open, the process holds two sessions with the server:
  the agent's and the window's.
- The window's lists (files, pending versions, activity) are as fresh as
  the last time the screen was opened or refreshed. An action on a
  version is sent as it is: the server refuses what no longer holds (a
  version that is gone, a removal that has begun), the refusal is shown
  as a sentence, and the action is shown as done only after the server
  said so, with the lists read again.
- The recovery words pass through ordinary strings of the window's model
  while they are typed and shown. They are dropped when the step is done
  or the window is closed, but not wiped from memory the way the agent's
  keys are.
- The tray's icons are named, not sent as pixels. A host that honours
  neither the icon theme nor `IconThemePath` shows its placeholder.
- A click on a notification does what the desktop makes of it; no action
  is attached.
- Not in the window because the agent does not have them yet: exclusions,
  a bandwidth cap, and the request to start at login (M8, with the
  package).
- Real sessions (GNOME with and without a tray extension, Cinnamon, KDE),
  a screen reader and folder grants through the portal are checked by a
  person (P02, P03, B03, gate G9). The automated evidence is the screens
  drawn without a display, the sentences of `facts` and `presence`, the
  session driven against the real server, the tray item and the
  notifications on a bus of the test's own, and the real window on a
  virtual display.
