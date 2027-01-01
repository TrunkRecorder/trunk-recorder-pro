# The updater (Mac and Windows)

Trunk Recorder Pro says when there's a newer version (**v… available**, beside the version in the sidebar), and links to its
download for the recorder's computer. On a Mac and Windows, the
[Trunk Recorder Pro Updater](https://github.com/jlutz33/trunk-pro-updater) can download it for you: a small program of its own that runs in the
background, without a window or an icon. **It installs nothing.**

## Set it up

Download it from [its releases page](https://github.com/jlutz33/trunk-pro-updater/releases), open it, and choose to turn it on. Its
[README](https://github.com/jlutz33/trunk-pro-updater#readme) has the steps, and how to turn it off. There is none for Linux, a Raspberry Pi or Docker.

It works with the recorder of the same user account, whichever config that has, and only while **Check for updates** is on (on the
[Platform page](../guides/dashboard.md)).

## When a new version is out

1. The recorder finds it, within a day.
2. The updater downloads it and checks it against the release's checksums.
3. A notification on the recorder's computer says it's ready to install. Click it to show the download. On Windows it comes from the icon by the
   clock, so only when the recorder was started with `trunk-pro-launcher.exe`. On a Mac it comes from the app, and macOS asks once
   whether the app may send notifications.
4. The menu of the recorder's icon (the Mac's menu bar or Dock, Windows' icon by the clock) has **Show the Download of** that version, which
   shows the file too, for as long as it's there.
5. **v… available** says where the file is. If it couldn't be downloaded, it says why, and has the link to download it yourself.

Then install it as you did the first time: quit Trunk Recorder Pro, and

- **Mac:** open the disk image, drag **Trunk Recorder Pro** to **Applications**, and choose **Replace**.
- **Windows:** unzip it over the folder you have.

Your settings and recordings stay. The download is removed once the new version runs, and only the newest is kept.

## Where the downloads are

In `updates`, beside the default settings: `~/Library/Application Support/trunk-pro/updates/` on a Mac, `%APPDATA%\trunk-pro\updates\` on
Windows. The recorder writes to that folder only if the updater has made it.
