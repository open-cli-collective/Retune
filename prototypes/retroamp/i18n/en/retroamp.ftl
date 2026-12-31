### Everything that Retroamp says, in English. The other languages translate this.
###
### The comment above a text says where it is, for whoever translates it. "Max 9"
### is the number of letters that its place has room for, whatever the language,
### without those of the values in it. A test checks them. Without one the place grows, or the end is cut off with
### an ellipsis.

## Now and then, in several windows

# Button that starts to connect an account, or connects it again.
# Max 22
connect-button = CONNECT
# Button that disconnects the account.
disconnect-button = DISCONNECT
# In place of a list or number that is still being read.
loading = Loading...
# How many tracks a list has.
# Max 14
tracks = { $count ->
    [one] { $count } track
   *[other] { $count } tracks
}
# At the end of a list: how many tracks, and how long they play, such as "7 tracks, 35:50".
tracks-and-length = { tracks }, { $length }
# How long a list plays when it is more than an hour, such as "2h 05m". Minutes always have two digits.
hours-and-minutes = { $hours }h { $minutes }m
# Between the parts of a list in a sentence or line, such as "MPEG audio file, 320 kbps".
list-comma = { ", " }
# A list or column of the user's own playlists cannot be opened, because Spotify keeps its tracks to itself.
playlist-not-shared = Spotify does not share this playlist's tracks
# In the column of when a track was played or added.
# Max 14
today = Today
# Max 14
yesterday = Yesterday

## The player: the small main window

# In the display of the empty player, which has no music at all and no Spotify account.
# Max 33
suggest-connecting = Connect Spotify to start
# In the display of the empty player: "ML" is what is written on the button that opens the library. Keep ML.
# Max 33
suggest-finding = Press ML to find music
# In the display of the player while nothing plays.
# Max 33
suggest-playing = Press play
# In the display while someone drags the position in the track, such as "Seek to 1:05 / 3:20".
seek-to = Seek to { $time } / { $length }
# In the display while someone drags the volume.
volume-percent = Volume: { $percent }%
# Below the display, with the volume from 0 to 100.
# Max 8
volume-short = VOL { $percent }
# Below the display: what plays is a file on this computer. The same place says SPOTIFY for the others.
# Max 10
playing-local = LOCAL
# Below the display: how good the sound of the track is, in kilobits per second.
# Max 11
bitrate = { $rate } kbps
# Switch with a light that plays the tracks in random order.
# Max 9
shuffle-switch = SHUFFLE
# Switch with a light that plays all tracks again and again.
# Max 8
repeat-switch = REPEAT
# The same switch, when it repeats only the one track. "REP" is short for REPEAT.
# Max 8
repeat-one-switch = REP 1
# Button of the system's window that chooses files and folders to add to the library.
add-files-button = Add

## Messages that scroll through the display of the player for a few seconds

# Spotify wants another permission before Retroamp may play. The library opens and shows how.
says-allow-playing = Spotify needs one more OK to play
says-adding = Adding music...
says-added = { $count ->
    [one] Added { $count } track
   *[other] Added { $count } tracks
}
# After someone wants something that needs a Spotify account.
says-connect-spotify-first = Connect Spotify first
# Spotify's page is open in the web browser, and the user goes on there.
says-continue-in-browser = Continue in your browser
says-spotify-connected = Spotify connected
says-spotify-disconnected = Spotify disconnected
# The importer is a window of its own that takes over what was played from Last.fm.
says-opening-importer = Opening the importer...
says-importer-open = The importer is open
# Sync: reading the user's library from Spotify.
says-syncing = Syncing with Spotify...
says-syncing-already = Spotify is syncing already
# Spotify allows only so many questions in a time.
says-sync-waits = Spotify asks to wait. The sync continues later
says-synced = Spotify library synced
# { $file } is the name of the file.
says-exported = Library exported to { $file }
# All music and settings now are those of a backup.
says-restored = { $count ->
    [one] Library restored: { $count } track
   *[other] Library restored: { $count } tracks
}
# The music of a backup was added to the library.
says-merged = { $count ->
    [one] Merged a library of { $count } track
   *[other] Merged a library of { $count } tracks
}
# Someone asks for information while no track is selected.
says-select-first = Select a track first

## The playlist, below the player

# Name of the list of what is playing, on the button that chooses another list.
# Max 33
now-playing = Now playing
# Name of the list of the whole library. It is also the first of the views in the library window.
# Max 22
all-music = All music
# Next to that button while the lists to choose from are shown.
# Max 30
choose-a-list = Choose a list

## Last.fm, a strip below the player. Scrobbling is what Last.fm calls noting what someone plays

# The line about the account. All of them start with "Last.fm:".
# Max 64
lastfm-loading = Last.fm: loading...
# The user has to agree on the page of Last.fm that is open in the browser.
# Max 64
lastfm-allow = Last.fm: allow Retune in your browser
# Max 64
lastfm-signed-out = Last.fm: signed out, connect again
# This copy of the program cannot use Last.fm.
# Max 64
lastfm-not-available = Last.fm: not available
# Max 64
lastfm-not-connected = Last.fm: not connected
# { $name } is the name of the account, with at most 15 letters.
# Max 49
lastfm-scrobbling = Last.fm: scrobbling as { $name }
# Max 49
lastfm-connected = Last.fm: connected as { $name }, not scrobbling
# Switch with a light: whether what plays is noted at Last.fm.
scrobble-switch = SCROBBLE
# Messages in the display of the player.
says-lastfm-connected = Last.fm connected
says-connect-lastfm-first = Connect Last.fm first

## The preferences

# Name of the window, in its title bar.
# Max 40
preferences-title = PREFERENCES
# Headings of the two parts.
# Max 30
audio-heading = AUDIO
# Max 30
library-heading = LIBRARY
# Names in front of the switches. Quality is that of the sound from Spotify.
# Max 17
quality-label = Quality
# Which program plays the music of Spotify: Retroamp or Spotify's own app.
# Max 17
play-with-label = Play with
# Max 17
volume-label = Volume
# In front of the switch NO GAPS BETWEEN TRACKS.
# Max 17
albums-label = Albums
# In front of how much of a track has to be played to count: 50%, 75%, 90% or AT THE END.
# Max 17
counts-label = Counts as played
# In front of how large the store for music from Spotify may be, such as 5 GB.
# Max 17
cache-label = Audio cache
# Max 17
sorting-label = Sorting
# Max 17
account-label = Account
# In front of the menu that chooses the language.
# Max 17
language-label = Language
# Switches for the quality. All three are in one line, with at most 45 letters together.
quality-normal = NORMAL
quality-high = HIGH
quality-very-high = VERY HIGH
# Switch: Spotify's own app plays the music. The other choice is RETROAMP.
play-with-spotify = SPOTIFY APP
# Switch: loud and quiet tracks play equally loud.
# Max 53
same-volume = SAME FOR ALL TRACKS
# Switch: the next track starts without a pause.
# Max 53
no-gaps = NO GAPS BETWEEN TRACKS
# Switches: a track counts as played after that much of it.
# Max 4
percent-played = { $percent }%
# Switch: a track counts as played only when it has ended.
# Max 25
at-the-end = AT THE END
# Switch: The Beatles are sorted under B. The English article is meant, so keep "THE".
# Max 53
ignore-the = IGNORE A LEADING "THE"
# Switch: everything that is saved in Spotify gets into the library by itself.
# Max 53
add-all-of-spotify = ADD MY ENTIRE SPOTIFY LIBRARY
# Switch: connects to Spotify by itself.
# Max 53
connect-at-start = CONNECT WHEN RETROAMP STARTS
# First line in the menu of languages: that of the computer. The others are ENGLISH, DEUTSCH and so on.
# Max 20
system-language = SYSTEM
# Switches for how large the store for music may be.
# Max 8
cache-size = { $size } GB
# How full the store for music is. It is in one line with both buttons after it, with at most 41 letters together, without the numbers.
cache-used = { $used } of { $limit } GB used
# For { $used }, when it is less than that. Write the number as the language does, such as 0,1.
less-than-a-bit = less than 0.1
cache-empty = Empty
cache-clearing = Clearing...
# Buttons that delete the stored music: all of it, or what was stored in another quality than the one that is chosen now.
clear-all = CLEAR ALL
clear-others = CLEAR OTHER QUALITIES
# The Spotify account, in front of the button CONNECT or DISCONNECT.
# Max 24
account-connected = Connected
# Max 24
account-not-connected = Not connected
# Max 24
account-needs-permissions = New permissions needed
# The line at the bottom of the window.
# Max 76
saved-right-away = Every change is saved right away.
# The line at the bottom, when Spotify's own app plays.
# Max 76
spotify-app-plays = The Spotify app plays, so quality, gaps and cache do not apply.

## The menus at the top of the screen, as macOS words them

about-menu = About Retroamp
preferences-menu = Preferences…
hide-menu = Hide Retroamp
hide-others-menu = Hide Others
show-all-menu = Show All
quit-menu = Quit Retroamp
file-menu = File
info-menu = Get Info
sync-menu = Sync from Spotify
# Opens the window that takes over what was played from Last.fm.
importer-menu = Last.fm Importer…
add-files-menu = Add Local Files or Folders…
export-menu = Export Library…
# Replaces the library with a backup.
restore-menu = Restore Library…
# Adds a backup to the library.
merge-menu = Merge Library…
edit-menu = Edit
cut-menu = Cut
copy-menu = Copy
paste-menu = Paste
select-all-menu = Select All
view-menu = View
# In View. In it are the names of the two programs, Retune and Retroamp, to switch between them.
player-menu = Player
controls-menu = Controls
play-pause-menu = Play/Pause
previous-menu = Previous
next-menu = Next
account-menu = Account
connect-menu = Connect to Spotify…
disconnect-menu = Disconnect from Spotify
# In the menu Account, only to read: how things are with the account.
status-looking = Looking for the account…
status-permissions = Connected, new permissions needed
status-connected = Connected
status-not-connected = Not connected
window-menu = Window
minimize-menu = Minimize
close-menu = Close
# The text of About Retroamp where the system has no window for that.
about-text = Retroamp, a small player for Retune
ok-button = OK

## Restoring or merging a library, in windows of the system

# Name that is suggested for the file of an export. Keep ".json".
export-file-name = Retune Library.json
# Buttons of the window that chooses the file of a backup.
restore-button = Restore
merge-button = Merge
# The question before everything is replaced, and what is below it.
replace-question = Replace your library?
replace-detail = { $count ->
    [one] This puts the { $count } track, the playlists and the settings of the backup in place of yours. It cannot be undone.
   *[other] This puts the { $count } tracks, the playlists and the settings of the backup in place of yours. It cannot be undone.
}
# Answers to the question.
replace-button = Replace
cancel-button = Cancel

## Get Info: a window about one track

# Name of the window, in its title bar.
# Max 40
info-title = GET INFO
# Names in front of what is known about the track.
# Max 14
info-name = Name
# Max 14
info-artist = Artist
# Max 14
info-album = Album
# The number of the track on the album.
# Max 14
info-track = Track
# Max 14
info-genre = Genre
# How long it plays.
# Max 14
info-time = Time
# When the album came out.
# Max 14
info-released = Released
# The kind of file, such as MP3.
# Max 14
info-kind = Kind
# How often it was played.
# Max 14
info-plays = Plays
# Max 14
info-last-played = Last played
# When it was added to the library.
# Max 14
info-added = Added
# Why it is in the library, such as "Local file" or "Saved in Spotify".
# Max 14
info-from = From
# In front of "Plays only when you choose it".
# Max 14
info-skipped = Skipped
# Where the file is.
# Max 14
info-file = File
# Max 14
info-spotify-id = Spotify ID
# In front of "No. Save it to see more".
# Max 14
info-in-library = In library
# Below the others, in front of five stars.
# Max 13
info-rating = Rating
# After the stars, when the rating is that of the whole album.
# Max 24
info-album-rating = from the album
# What stands after those names. The library has the genre { $genre }, and Spotify another one.
info-other-genre = { $genre } (Spotify says { $original })
# The number of a track on an album with more than one disc.
# Max 49
info-on-disc = { $track } on disc { $disc }
# Max 49
info-skipped-why = Plays only when you choose it
# Max 49
info-not-in-library = No. Save it to see more
# It was not played yet.
# Max 49
info-never = Never
# Nobody knows when it was added.
# Max 49
info-unknown-date = Unknown
# After "From". More than one of these can follow each other, with a comma between them.
from-file = Local file
from-saved-track = Saved in Spotify
from-saved-album = Saved album { $album }
# It is no longer saved in Spotify, but stays in Retune.
from-retune = Kept in Retune
from-unknown = Sync from Spotify to see all

## The library window: names of tabs, lists and columns

# Tab with the user's own music. The other tab is SPOTIFY.
# Max 11
library-tab = LIBRARY
# Headings in the list on the left. Below them are the views and playlists.
# Max 20
my-music = MY MUSIC
# Max 20
playlists = PLAYLISTS
# Views below MY MUSIC.
# Max 22
view-added = Recently added
# Max 22
view-played = Recently played
# Max 22
view-most = Most played
# Max 22
view-rated = Top rated
# Max 22
view-never = Never played
# Names of columns.
# Max 14
column-title = TITLE
# Max 14
column-artist = ARTIST
# Max 14
column-album = ALBUM
# Max 14
column-genre = GENRE
# Max 6
column-year = YEAR
# The number of the track on its album.
# Max 7
column-track = TRACK
# The number of the disc.
# Max 6
column-disc = DISC
# How long the track plays.
# Max 6
column-time = TIME
# How often it was played.
# Max 7
column-plays = PLAYS
# Five stars.
# Max 11
column-rating = RATING
# Max 14
column-last-played = LAST PLAYED
# When it was added to the library.
# Max 14
column-added = ADDED
# The kind of file, such as MP3.
# Max 14
column-kind = KIND
# Kilobits per second.
# Max 7
column-kbps = KBPS
# Name of the list of artists.
# Max 20
column-artists = ARTISTS
# Max 20
column-albums = ALBUMS
# Name of the list of tracks, and of the column with how many tracks an artist or album has.
# Max 10
column-tracks = TRACKS
# Name of the list of albums, singles and compilations of an artist.
# Max 20
column-release = RELEASE
# Whether it is an album, a single or a compilation.
# Max 13
column-type = TYPE
# The first line of the lists of genres, artists and albums, which chooses all of them.
# Max 20
all-genres = { $count ->
    [one] All ({ $count } genre)
   *[other] All ({ $count } genres)
}
# Max 20
all-artists = { $count ->
    [one] All ({ $count } artist)
   *[other] All ({ $count } artists)
}
# Max 20
all-albums = { $count ->
    [one] All ({ $count } album)
   *[other] All ({ $count } albums)
}
# In the list of genres: the tracks that have none.
# Max 22
no-genre = No genre
# In the lists: the name of an artist or album is not known.
# Max 17
unknown = Unknown
# Max 17
unknown-artist = Unknown Artist
# Max 17
unknown-album = Unknown Album

## The library window: the buttons at the bottom, about the selected line. All that are there at one time are in one line, so shorter is better

play-button = PLAY
# Puts it after what is already playing. Keep the plus.
add-button = + ADD
# Opens the panel that chooses lists and columns.
columns-button = COLUMNS
# Opens the selected album.
open-button = OPEN
open-album-button = OPEN ALBUM
open-artist-button = OPEN ARTIST
# Saves it in the user's library at Spotify, or takes it out again. PLAY, + ADD, SAVE TRACK, OPEN ALBUM and MORE can be there together, with at most 40 letters.
save-track-button = SAVE TRACK
remove-track-button = REMOVE TRACK
save-album-button = SAVE ALBUM
remove-album-button = REMOVE ALBUM
# Switch with a light: whether the user follows this artist on Spotify.
follow-switch = FOLLOW
following-switch = FOLLOWING
# Reads more of a long list.
more-button = MORE

## The library window: the panel that chooses lists and columns

# Headings in the panel.
# Max 13
lists-heading = LISTS
# Max 24
columns-heading = COLUMNS
# Below the names of columns, of which some have a gold light, because the window is not wide enough for them.
# Max 53
no-room = No room for the gold ones. Click one to see it.

## The library window: messages next to the buttons at the bottom

# Someone wants to play something that is on Spotify.
says-connect-to-play = Connect Spotify to play this
says-added-to-queue = { $count ->
    [one] Added { $count } track to what is playing
   *[other] Added { $count } tracks to what is playing
}
says-track-saved = Track saved
says-track-removed = Track removed
says-album-saved = Album saved
says-album-removed = Album removed
# { $name } is an artist on Spotify.
says-following = Following { $name }
says-not-following = No longer following { $name }
# The list on the left has a line "Connect again" for this.
says-connect-to-follow = Connect again in the list to follow artists
says-type-first = Type what to look for first
says-paste-id-first = Paste the Client ID first
# The address is on the clipboard.
says-address-copied = Copied. Paste it on Spotify's site.
says-waiting-for-browser = Waiting for Spotify in your browser...
says-searching = Searching...
# How many of all there are the list has so far, such as "20 of 214 tracks".
some-artists = { $shown } of { $count ->
    [one] { $count } artist
   *[other] { $count } artists
}
some-albums = { $shown } of { $count ->
    [one] { $count } album
   *[other] { $count } albums
}
some-tracks = { $shown } of { $count ->
    [one] { $count } track
   *[other] { $count } tracks
}
some-releases = { $shown } of { $count }

## The library window: the Spotify tab

# Button next to the field to search in.
# Max 14
search-button = SEARCH
# In the empty list, before the first search. SEARCH is that button.
# Max 74
search-hint = Type a name above, then click { search-button }.
# Headings in the list on the left. Below the first is what the user searched for, and below the second the artists that they follow.
# Max 20
searches = SEARCHES
# Max 20
following = FOLLOWING
# A line below FOLLOWING that connects the account again, because Spotify wants another permission.
# Max 22
connect-again = Connect again
# Goes back to the last page. Keep the arrow.
# Max 10
back-button = ◂ BACK
# On the page of an artist: how many albums, singles and compilations there are, and how many of them the user has.
# Max 50
releases = { $count ->
    [one] { $count } release
   *[other] { $count } releases
}
# Max 50
releases-and-mine = { releases }, { $mine } in your library
# In a list of releases: what kind it is.
# Max 13
type-album = Album
# Max 13
type-single = Single
# Max 13
type-compilation = Compilation
# The kind of a file, such as "MPEG audio file" or "Apple Lossless audio file".
kind-of-file = { $format } audio file
# In a narrow column: the track is in the user's library.
# Max 8
saved-mark = SAVED

## The library window: connecting Spotify, in four steps

# Heading.
# Max 60
connect-heading = CONNECT SPOTIFY TO START
# "App" is an entry that every user makes on Spotify's site for developers. It costs nothing.
# Max 83
connect-step-1 = 1. Create your own free app on Spotify's site.
# "Web API" and "Redirect URI" are what Spotify's site calls them, in English only. An address with 30 letters follows. Keep the spaces, which put it below the text of step 1.
# Max 53
connect-step-1-details = { "   " }Choose Web API. Redirect URI: { $address }
# Opens Spotify's site in the browser.
# Max 22
open-site-button = OPEN THE SITE
# Copies that address.
# Max 22
copy-address-button = COPY THE URI
# "Client ID" is what Spotify's site calls it.
# Max 83
connect-step-2 = 2. Paste its Client ID here.
# Max 11
paste-button = PASTE
# Max 83
connect-step-3 = 3. Allow Retune in the browser, then come back.
# The line at the bottom. Spotify Premium is what one pays for.
# Max 100
connect-note = Not connected. Playing needs Spotify Premium.
# Heading, after the account is connected: one permission is still missing.
# Max 60
allow-heading = ONE MORE STEP
# Max 98
allow-why = Spotify asks once more before Retune may play music.
# Max 98
allow-how = Allow it in the browser, then come back.
# Opens that page of Spotify.
# Max 22
allow-button = ALLOW PLAYING
# Goes on without it for now.
# Max 22
later-button = LATER

## What Retune itself reports, about reading the library from Spotify. Max does not apply: these scroll through the display of the player

nothing-to-review = There is nothing to review.
review-expired = This revision of the review list has expired.
sync-failed = Retune couldn’t sync Spotify; your cached library is unchanged. The network may be blocking Spotify. Try another network or VPN, then sync again.
# What is read right now.
syncing-tracks = Syncing saved tracks…
syncing-albums = Syncing saved albums…
syncing-shows = Syncing saved podcasts…
syncing-episodes = Syncing saved episodes…
syncing-audiobooks = Syncing saved audiobooks…
saving-library = Saving library…
synced-without-genres = Imported without genres (Spotify rate limit) — genres will fill in on a later sync.
# Only a part of the library could be read. { $next } is one of the three sentences below.
sync-partial = Partial import. { $next }
# The same, with how far each part got, such as "2 of 5 albums, podcasts pending".
sync-partial-progress = Partial import ({ $progress }). { $next }
# { $time } is a time, such as "14:30" or "29 Dec 2026, 14:30".
partial-goes-on = It will finish automatically after { $time }.
# "Development Mode" is what Spotify calls the limits for apps of one's own.
partial-quota = Spotify's Development Mode quota is used up. Sync again after Spotify resets it.
# { sync-menu } is the item in the menu File.
partial-later = Choose File > { sync-menu } later to finish.
# One part in { $progress }: how many were read of how many.
progress-of = { $done } of { $total } { $section ->
    [albums] albums
    [shows] podcasts
    [episodes] episodes
    [audiobooks] audiobooks
   *[tracks] tracks
}
# One part in { $progress }: it has not begun.
progress-pending = { $section ->
    [albums] albums
    [shows] podcasts
    [episodes] episodes
    [audiobooks] audiobooks
   *[tracks] tracks
} pending

## What Retune itself reports, about Spotify and playing. The display of the player scrolls, but the library window cuts off what is longer than about 45 letters, so shorter is better

client-id-missing = The Spotify Client ID is missing
connection-changed = The Spotify account changed. Try again
sign-in-running = Already waiting for Spotify in your browser
# { $port } is a number that programs talk through.
sign-in-port-taken = Another program uses port { $port }
sign-in-timed-out = Nobody answered in the browser
# The user or Spotify said no in the browser.
sign-in-denied = Spotify was not allowed
sign-in-failed = Connecting to Spotify failed
sign-in-expired = Spotify signed out. Connect again
# Playing was allowed for another account than the connected one.
account-mismatch = That was another Spotify account. Try again
permissions-missing = Connect Spotify again for new permissions
browser-not-opened = The browser did not open
# The sign-in is kept in the safe place of the system for passwords.
sign-in-inaccessible = The Spotify sign-in cannot be read or saved
spotify-unreachable = Spotify cannot be reached
spotify-unavailable = Spotify has a problem. Try again later
# Spotify allows only so many questions in a time.
spotify-limited = Spotify asks to wait
spotify-limited-until = Spotify asks to wait until { $time }
quota-used-up = Spotify's quota is used up
quota-used-up-until = Spotify's quota is used up until { $time }
# { $status } is a number such as 403.
spotify-refused = Spotify refused (HTTP { $status })
# A change, such as saving an album, may have reached Spotify or not.
change-uncertain = Check in Spotify whether that worked
playback-rejected = Playing needs Spotify Premium
playback-reauthorized = Spotify may play again. Try again
# Retroamp cannot play music from Spotify by itself.
built-in-unavailable = Retroamp cannot play Spotify now
built-in-restarting = Starting the player again...
built-in-stopped = The player stopped unexpectedly
file-playback-unavailable = Files cannot be played now
# When Spotify's own app is to play.
no-spotify-device = Open the Spotify app first
no-audio-device = Paused: no audio device works
audiobooks-unsupported = Audiobooks cannot be played yet
# { $name } is a track. The next one plays.
track-unavailable = Not available: { $name }
nothing-playing = Nothing is playing
no-track-chosen = Choose a track to play
nothing-to-play = There is nothing to play
# "Enabled" is what tracks are that are not skipped.
no-enabled-track = All of these tracks are skipped
file-not-in-library = This file is not in the library
queue-changed = The queue changed. Try again
playlist-changed = The playlist changed. Try again
library-changed = The library changed. Try again
playlist-not-found = This playlist is gone
playback-replaced = Something else plays now
playback-stopped = Playing was stopped
spotify-was-disconnected = Spotify was disconnected
playback-not-started = Playing did not start
# { $cause } is another of these texts. The volume is saved, but the player does not follow it yet.
volume-not-applied = Volume saved, but not set: { $cause }
repeat-not-applied = Repeat saved, but not set: { $cause }
# What played before does not go on.
playback-not-resumed = Cannot go on playing: { $cause }

## What Retune itself reports, about the library. As short as those about Spotify

change-not-saved = The change could not be saved
# Files may be damaged after restoring a backup went wrong. Nothing can be saved until then.
recovery-required = Restart Retroamp to repair the library
# A sync or an import is changing it.
library-busy = The library is busy. Try again soon
track-not-in-library = This track is no longer in the library
import-running = Files are being added already
# { $file } is the name of the first one.
files-not-added = { $count ->
    [one] Could not add { $file }
   *[other] Could not add { $count } files, such as { $file }
}
# Someone removes a track, but nothing was ever synced.
sync-before-removing = Sync from Spotify before removing tracks

## What Retune itself reports, about Last.fm, files and starting. As short as those about Spotify

# Last.fm's saved data cannot be read or written. Shown also in the strip, in place of the account.
lastfm-storage-failed = Last.fm is off. Restart Retroamp to repair it
# Shown also in the strip. Last.fm does not accept this program any more.
lastfm-rejected = Last.fm refuses this version of Retroamp
lastfm-unreachable = Last.fm has a problem. Try again later
lastfm-refused = Last.fm refused
# The user took too long to agree in the browser.
lastfm-sign-in-expired = Last.fm waited too long. Connect again
lastfm-sign-in-replaced = The Last.fm sign-in was cancelled
lastfm-sign-in-failed = Connecting to Last.fm failed
# The window of the Last.fm importer hangs.
importer-not-responding = Close the window of the importer first
importer-not-opened = The importer did not open
# { $program } is the name of a program's file, such as "retune-desktop".
program-not-installed = Not installed next to Retroamp: { $program }
program-not-started = Could not start { $program }
# After Player > Retune was chosen twice.
player-already-opening = Another player is opening already
# Printed in a terminal when Retroamp cannot start. { $folder } is a path.
folder-in-use = Another Retune is using { $folder }
# Printed in a terminal as well.
data-not-loaded = The data of Retune could not be read
# When it starts, in the display of the player only. { $file } is the name of the file that keeps the damaged library.
library-damaged = The library was damaged and is empty now. The old one is in { $file }
spotify-sign-in-damaged = The Spotify sign-in was damaged. Connect again
# Of the library, what was synced from Spotify is missing.
spotify-library-not-loaded = The music from Spotify could not be loaded
backup-not-written = The backup could not be written
backup-not-read = The backup could not be read
backup-invalid = This file is no backup, or it is damaged
backup-unsupported = This backup is from another version of Retune
cache-not-cleared = The audio cache could not be cleared

backup-retune = Back Up Retune…
restore-retune = Restore Retune…
backup-saved = Backup verified and saved. Audio files and sign-in credentials are excluded.
restore-detail = { $date } · { $count } tracks{ $account }. Replace all Retune data, including any import work? Retroamp will quit. Reopen it to finish restoring. A safety copy will be saved in the app data folder.
backup-label = Retune backup

relink-folder = Relink Music Folder…
relink-detail = Matched { $matched }. Missing { $missing }. Conflicts { $conflicts }. Only matched references will change. No files will be moved or copied.
relink-done = Relinked { $count } tracks.
relink-action = Relink

relink-question = Some restored music files are missing. Locate a music folder now?
