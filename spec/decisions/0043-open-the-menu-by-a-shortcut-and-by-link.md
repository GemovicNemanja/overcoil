# 0043 — Open the menu by a shortcut and by link

**Status:** Proposed
**Date:** 2026-12-14
**Supersedes:** —
**Superseded by:** 0044 in part: that the shell opens the menu by pressing the status item's button, and that a link which starts the app is met by looking for the status item again

## Context

The menu bar icon's menu is the app's home ([decision 0015](0015-host-the-menu-bar-extra-in-the-app-as-a-login-item.md),
`ARCHITECTURE.md` §9.7), and the only way into it is a click on the icon. The owner asked for two more,
on 2026-12-14: a keyboard shortcut that opens the menu from any app, Option-Command-O unless the
settings file names another, and links a launcher such as Raycast opens, one for the menu and one
for the decision window at its first page. Nothing about either is a decision: they only choose
what to show, as the item links of [decision 0009](0009-post-from-the-helper-and-open-items-by-url.md)
do.

The shortcut has to reach the app while another app is in front, and macOS offers three ways:

- **A global event monitor** (`NSEvent.addGlobalMonitorForEvents`) or **an event tap**
  (`CGEventTapCreate`). Rejected. Both see every key the person types in every app, so macOS
  delivers key events to them only after the person grants Accessibility or Input Monitoring in
  System Settings, a permission far wider than one shortcut needs, and the monitor can't keep the
  key from the app in front.
- **The hot key API** (`RegisterEventHotKey` in Carbon's HIToolbox). Chosen. The app names one key
  and its modifiers; the window server sends the app a `kEventHotKeyPressed` event for that
  combination alone and keeps the key from the app in front. It needs no permission, and nothing
  else the person types reaches Overcoil. The macOS 27.2 SDK declares it available from Mac OS X
  10.0, with no deprecation.
- **A package around it**, such as a shortcut-recorder library. Rejected: the shortcut is a line of
  the settings file, with no recorder to draw, and the hot key API is a few calls.

The links need nothing new: the app already claims the `overcoil` scheme, and LaunchServices starts
the app for a link when it isn't running.

## Decision

1. **The settings file names the shortcut.** `menu_bar.shortcut` is a preference
   ([settings-file.md](../storage/settings-file.md#keys-and-sections)), `option+command+o` by
   default, applied on save with no Touch ID: the modifiers it holds, each once in the order
   `control`, `option`, `shift`, `command`, each followed by `+`, then a letter, a digit, `f1` to
   `f12` or `space`. It holds `control`, `option` or `command`, so it never takes a key the person
   types into another app. `none` turns it off. A value its type refuses is a problem the menu's
   settings line reports, and the default applies, as for any preference. The runtime reads and
   checks it and reports it in `runtime.status`, as it does `menu_bar.show`.
2. **The app registers it while the icon shows.** The `app` core holds the shortcut in force in its
   snapshot while `menu_bar.show` is true and the value isn't `none`; the shell registers it with
   `RegisterEventHotKey`, exclusively (`kEventHotKeyExclusive`), when it appears or changes, and
   unregisters it when it goes. A press sends the core its action, and the core asks the shell to
   open the menu or to close it while it shows, as a click on the icon does.
3. **A shortcut taken elsewhere is given up quietly.** When another process already registered the
   combination, the registration fails. The app keeps working without it, shows nothing, and the
   core writes one line to the app's log naming the shortcut; it tries again when the value
   changes or the app starts again. No dialog, notice or settings problem reports it: the runtime
   doesn't register the shortcut, so it can't know.
4. **Two links open a surface.** `overcoil://menu` opens the menu, and leaves it open while it
   shows. `overcoil://needs-you` opens the decision window at the first page waiting, as that
   page's Needs you row does, a waiting run's with its Touch ID dialog up, and with nothing waiting
   it opens nothing. Like the item links, they only select what to show: they never approve,
   confirm, run or grant anything, and the app treats them as untrusted input, refusing any other
   path. With `menu_bar.show` false there is no menu, so `overcoil://menu` opens nothing.

## Consequences

- **A key in another app's own menus isn't a registration.** The hot key API refuses only a
  combination another process registered with it, so a shortcut that an app in front uses as a
  menu's key equivalent registers, and Overcoil takes that key while it holds it. The comment
  block's example says how to name another.
- **The key is a position on the keyboard.** The hot key API takes a virtual key code, which names
  where a key sits on an ANSI keyboard, not the character it types, so `option+command+o` is the key
  that types O on a US layout, wherever another layout puts the letter.
- **The shell links Carbon's HIToolbox** for the hot key calls alone, behind a protocol the tests
  replace, so no test registers a real shortcut.
- **Opening the panel is the menu bar's own.** The shell opens the menu by pressing the status
  item's button, as a click does, so the menu bar extra keeps the panel's state; it closes it as
  `Effect::CloseMenu` already does.
- **Unverified without the app on the screen:** the panel opening and taking the keyboard when the
  shortcut is pressed while another app is in front; a link that starts the app, whose menu bar
  extra may not have put its status item in the menu bar when the link's action arrives, which the
  shell meets by looking for the status item again for up to two seconds; and the registration's
  failure for a combination another app registered. The matrix's `menu-shortcut-and-links` walk
  covers them.
