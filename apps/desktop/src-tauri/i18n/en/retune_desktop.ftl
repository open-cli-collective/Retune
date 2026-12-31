# The menus, dialogs and window titles. PLATFORM() is "macos", "windows" or "linux".
# "&" stands before the letter that opens an item on Windows and Linux.

## Menu: the app itself

menu-preferences = Preferences…
menu-hide = Hide Retune
menu-hide-others = Hide Others
menu-show-all = Show All
menu-quit =
    { PLATFORM() ->
        [macos] Quit Retune
        [windows] &Exit
       *[other] &Quit
    }

## Menu: File

menu-file = File
menu-setup-library = Set Up Library…
menu-get-info = Get Info
# The window names this item too: messages.ts.
menu-sync = Sync from Spotify
menu-lastfm-importer = Last.fm Importer…
menu-add-files = Add Local Files…
menu-add-folder = Add Local Folder…
menu-export = Export Library…
menu-restore = Restore Library…
menu-merge = Merge Library…

## Menu: Edit

menu-edit = Edit
menu-undo = Undo
menu-redo = Redo
menu-cut = Cu&t
menu-copy = &Copy
menu-paste = &Paste
menu-select-all = Select &All

## Menu: View

menu-view = View
menu-zoom-in = Zoom In
menu-zoom-out = Zoom Out
menu-actual-size = Actual Size
menu-theme = Theme
menu-theme-system = System
menu-theme-light = Light
menu-theme-dark = Dark
menu-browser = Show/Hide Column Browser
menu-zebra = Toggle Zebra Striping
menu-player = Player

## Menu: Controls

menu-controls = Controls
menu-play-pause = Play/Pause
# The key that does the same.
key-space = Space
menu-previous = Previous
menu-next = Next

## Menu: Account

menu-account = Account
menu-connect = Connect to Spotify…
menu-disconnect = Disconnect
account-connected = Connected
account-permissions = Connected, new permissions needed
account-disconnected = Not connected

## Menu: Window

menu-window = Window
menu-minimize = &Minimize
menu-maximize =
    { PLATFORM() ->
        [macos] Zoom
       *[other] Ma&ximize
    }
menu-close-window =
    { PLATFORM() ->
        [windows] Close
       *[other] C&lose Window
    }

## Menu: Help

menu-help = Help
menu-about = About Retune
about-text =
    Retune { $version }

    Overlay edits stay local

## Dialogs that choose files

files-audio = Audio
files-library = Retune Library
file-name-library = Retune Library

## Before a backup replaces the library

replace-question = Replace your library? This cannot be undone.
replace-yes = Replace
replace-no = Cancel

## Window titles

title-preferences = Preferences
title-importer = Last.fm importer

## The importer window, when another player opened it

player-busy = The player does not respond.
player-gone = The player has quit.
player-permission = Allow Spotify playback in the player’s window first.

backup-retune = Back Up Retune…
restore-retune = Restore Retune…
backup-saved = Backup verified and saved. Audio files and sign-in credentials are excluded.
restore-detail = { $date } · { $count } tracks{ $account }. Replace all Retune data, including any import work? Retune will quit. Reopen it to finish restoring. A safety copy will be saved in the app data folder.
backup-label = Retune backup

relink-folder = Relink Music Folder…
relink-detail = Matched { $matched }. Missing { $missing }. Conflicts { $conflicts }. Only matched references will change. No files will be moved or copied.
relink-done = Relinked { $count } tracks.
relink-action = Relink

relink-question = Some restored music files are missing. Locate a music folder now?
