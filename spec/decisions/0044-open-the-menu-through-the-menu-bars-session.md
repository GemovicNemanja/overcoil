# 0044 — Open the menu through the menu bar's session

**Status:** Proposed
**Date:** 2026-12-14
**Supersedes:** 0043 in part: that the shell opens the menu by pressing the status item's button, and that a link which starts the app is met by looking for the status item again
**Superseded by:** —

## Context

[Decision 0043](0043-open-the-menu-by-a-shortcut-and-by-link.md) opens the menu bar icon's menu
for the shortcut `menu_bar.shortcut` and the link `overcoil://menu` the way a click does: the
shell pressed the status item's button (`NSStatusBarButton`'s `performClick`), and for a link that
started the app it looked for the status item again for up to two seconds. It left the panel
opening unverified without the app on the screen.

On the owner's Mac (Overcoil 0.8.13, macOS 27.2.1, arm64) neither opened the menu. The app's log
showed each `open overcoil://menu` arrive and the button pressed, and no panel. A throwaway
accessory app with its own bundle identifier, a SwiftUI `MenuBarExtra` in the window style and
`LSUIElement`, as Overcoil is, put an icon in the real menu bar for a few seconds and read the
outcome from inside itself:

- **A press of the button opens nothing from macOS 27.** The menu bar draws the icons in a process
  of its own (`MenuBarAgent`), and the app's status item holds the scene that process presents.
  `performClick` turned the button's state on, and no session, panel window or content appeared,
  also after the app asked to be activated first, which macOS left with the app in front.
- **The status item's `_requestExpandedInterfaceSession` opens the panel as a click does.** Sent
  while another app was in front, the status item's `expandedInterfaceSession` appeared within
  about 90 ms, SwiftUI's content appeared, and its `MenuBarExtraWindow` was visible, on the
  screen and key; the session's `cancel` closed it, and asking again opened it again. Asking
  again while the panel opened or showed changed nothing, so the ask can be repeated.
- **An ask before the menu bar has taken the item is lost.** Sent as the app finished launching,
  one ask opened nothing; asked again until the session appeared, the panel opened about 110 ms
  after launch.
- **The status items include copies.** The app holds one status item with a button and, for the
  menu bar's other places such as a second display's, copies with no button.
- **A link that starts the app arrives before it has finished launching.** AppKit calls
  `application(_:open:)` before `applicationDidFinishLaunching`, so the core received
  `overcoil://menu` before the launch's first read, when it can't know whether there is a menu,
  and opened nothing.
- **The shortcut reaches the app.** A press posted to the application's Carbon event queue reached a
  handler installed on the application's event target, as `CarbonHotKeys` installs it, in the
  SwiftUI app, and the panel toggled open and closed through the session. Option-Command-O is no
  shortcut macOS reserves: `com.apple.symbolichotkeys` holds none for it, and while the installed
  Overcoil ran, an exclusive registration of it from another process was refused with
  `eventHotKeyExistsErr` (-9878), as one of Control, Option and Command with the ninth function key
  was while a second process held it, and the app had logged no refusal of its own. Key presses
  posted with `CGEventPost` reach no hot key on macOS 27, so the press itself is the owner's to
  check on the screen.

## Decision

1. **From macOS 27 the shell asks the menu bar for the panel.** `EngineMenuPanel.open()` and
   `toggle()` send `_requestExpandedInterfaceSession` to the status item that has a button, as a
   click does, and look again a tenth of a second later, asking again until the status item's
   session shows, twenty looks in all; with no status item yet they look again. Closing stays as
   0043 has it: the session's `cancel`.
2. **Before macOS 27 the button is pressed once.** Where the status item has no such ask, the
   shell presses its button as before, once, since a second press would close the panel the first
   opened.
3. **The core keeps a menu link that arrives before its first read.** `overcoil://menu` received
   before the core has read whether there is a menu is kept, and the menu opens with the snapshot
   that first holds it, once; a read that finds the icon hidden ends the ask and opens nothing.
4. **The app's log says what happened.** The shell writes to the `dev.overcoil.app` subsystem,
   category `menu`: the shortcut registered or refused with its key code, modifiers and
   `OSStatus`, each press, and whether the panel opened after an ask or the looks ran out.

## Consequences

- **The ask is AppKit's own and undeclared.** The shell sends it only to a status item that
  answers to it, as it already reads `expandedInterfaceSession` and `cancel`; a macOS that drops
  it falls back to the button's press, which opens the panel on the systems before 27 and nothing
  on 27. A later macOS could change it without notice, which the matrix's
  `menu-shortcut-and-links` walk would show.
- **The menu bar chooses where the panel opens.** The ask goes to the app's own status item, not
  to a copy on another display, and the menu bar places the panel; on a Mac with two displays the
  walk checks that it opens under the icon of the menu bar the person is using.
- **A link opens the menu at most once.** A second `overcoil://menu` before the first read is the
  same ask, and the menu that opens is the one the first read shows.
- **Unverified without the app on the screen:** a press of the shortcut on the keyboard, the
  panel taking the keyboard when it opens from the shortcut or a link, and the placement on a
  second display. The `menu-shortcut-and-links` walk covers them.
