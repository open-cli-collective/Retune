### Everything that Retroamp says, in English. The other languages translate this.
###
### The comment above a text says where it is, for whoever translates it. "Max 9"
### is the number of letters that its place has room for, whatever the language,
### without those of the values in it. A test checks them. Without one the place grows, or the end is cut off with
### an ellipsis.

## Now and then, in several windows

# Button that starts to connect an account, or connects it again.
# Max 22
connect-button = CONNETTI
# Button that disconnects the account.
disconnect-button = DISCONNETTI
# In place of a list or number that is still being read.
loading = Caricamento…
# How many tracks a list has.
# Max 14
tracks = { $count ->
    [one] { $count } brano
   *[other] { $count } brani
}
# At the end of a list: how many tracks, and how long they play, such as "7 tracks, 35:50".
tracks-and-length = { tracks }, { $length }
# How long a list plays when it is more than an hour, such as "2h 05m". Minutes always have two digits.
hours-and-minutes = { $hours } h { $minutes } min
# A list or column of the user's own playlists cannot be opened, because Spotify keeps its tracks to itself.
playlist-not-shared = Spotify non condivide i brani di questa playlist
# In the column of when a track was played or added.
# Max 14
today = Oggi
# Max 14
yesterday = Ieri

## The player: the small main window

# In the display of the empty player, which has no music at all and no Spotify account.
# Max 33
suggest-connecting = Connetti Spotify per iniziare
# In the display of the empty player: "ML" is what is written on the button that opens the library. Keep ML.
# Max 33
suggest-finding = Premi ML per trovare musica
# In the display of the player while nothing plays.
# Max 33
suggest-playing = Premi play
# In the display while someone drags the position in the track, such as "Seek to 1:05 / 3:20".
seek-to = Vai a { $time } / { $length }
# In the display while someone drags the volume.
volume-percent = Volume: { $percent }%
# Below the display, with the volume from 0 to 100.
# Max 8
volume-short = VOL { $percent }
# Below the display: what plays is a file on this computer. The same place says SPOTIFY for the others.
# Max 10
playing-local = LOCALE
# Below the display: how good the sound of the track is, in kilobits per second.
# Max 11
bitrate = { $rate } kbps
# Switch with a light that plays the tracks in random order.
# Max 9
shuffle-switch = CASUALE
# Switch with a light that plays all tracks again and again.
# Max 8
repeat-switch = RIPETI
# The same switch, when it repeats only the one track. "REP" is short for REPEAT.
# Max 8
repeat-one-switch = RIP. 1
# Button of the system's window that chooses files and folders to add to the library.
add-files-button = Aggiungi

## Messages that scroll through the display of the player for a few seconds

# Spotify wants another permission before Retroamp may play. The library opens and shows how.
says-allow-playing = Spotify chiede un altro OK per suonare
says-adding = Aggiunta della musica…
says-added = { $count ->
    [one] { $count } brano aggiunto
   *[other] { $count } brani aggiunti
}
# After someone wants something that needs a Spotify account.
says-connect-spotify-first = Prima connetti Spotify
# Spotify's page is open in the web browser, and the user goes on there.
says-continue-in-browser = Continua nel browser
says-spotify-connected = Spotify connesso
says-spotify-disconnected = Spotify disconnesso
# The importer is a window of its own that takes over what was played from Last.fm.
says-opening-importer = Apertura dell’importazione da Last.fm…
says-importer-open = L’importazione da Last.fm è aperta
# Sync: reading the user's library from Spotify.
says-syncing = Sincronizzazione con Spotify…
says-syncing-already = Spotify si sta già sincronizzando
# Spotify allows only so many questions in a time.
says-sync-waits = Spotify chiede di aspettare. La sincronizzazione riprenderà più tardi
says-synced = Libreria Spotify sincronizzata
# { $file } is the name of the file.
says-exported = Libreria esportata in { $file }
# All music and settings now are those of a backup.
says-restored = { $count ->
    [one] Libreria ripristinata: { $count } brano
   *[other] Libreria ripristinata: { $count } brani
}
# The music of a backup was added to the library.
says-merged = { $count ->
    [one] Unito un backup di { $count } brano
   *[other] Unito un backup di { $count } brani
}
# Someone asks for information while no track is selected.
says-select-first = Prima seleziona un brano

## The playlist, below the player

# Name of the list of what is playing, on the button that chooses another list.
# Max 33
now-playing = In riproduzione
# Name of the list of the whole library. It is also the first of the views in the library window.
# Max 22
all-music = Tutta la musica
# Next to that button while the lists to choose from are shown.
# Max 30
choose-a-list = Scegli un elenco

## Last.fm, a strip below the player. Scrobbling is what Last.fm calls noting what someone plays

# The line about the account. All of them start with "Last.fm:".
# Max 64
lastfm-loading = Last.fm: caricamento…
# The user has to agree on the page of Last.fm that is open in the browser.
# Max 64
lastfm-allow = Last.fm: consenti Retune nel browser
# Max 64
lastfm-signed-out = Last.fm: disconnesso, connettiti di nuovo
# This copy of the program cannot use Last.fm.
# Max 64
lastfm-not-available = Last.fm: non disponibile
# Max 64
lastfm-not-connected = Last.fm: non connesso
# { $name } is the name of the account, with at most 15 letters.
# Max 49
lastfm-scrobbling = Last.fm: scrobbling come { $name }
# Max 49
lastfm-connected = Last.fm: connesso come { $name }, senza scrobbling
# Switch with a light: whether what plays is noted at Last.fm.
scrobble-switch = SCROBBLING
# Messages in the display of the player.
says-lastfm-connected = Last.fm connesso
says-connect-lastfm-first = Prima connetti Last.fm

## The preferences

# Name of the window, in its title bar.
# Max 40
preferences-title = PREFERENZE
# Headings of the two parts.
# Max 30
audio-heading = AUDIO
# Max 30
library-heading = LIBRERIA
# Names in front of the switches. Quality is that of the sound from Spotify.
# Max 17
quality-label = Qualità
# Which program plays the music of Spotify: Retroamp or Spotify's own app.
# Max 17
play-with-label = Riproduci con
# Max 17
volume-label = Volume
# In front of the switch NO GAPS BETWEEN TRACKS.
# Max 17
albums-label = Album
# In front of how much of a track has to be played to count: 50%, 75%, 90% or AT THE END.
# Max 17
counts-label = Vale come ascolto
# In front of how large the store for music from Spotify may be, such as 5 GB.
# Max 17
cache-label = Cache audio
# Max 17
sorting-label = Ordinamento
# Max 17
account-label = Account
# In front of the menu that chooses the language.
# Max 17
language-label = Lingua
# Switches for the quality. All three are in one line, with at most 45 letters together.
quality-normal = NORMALE
quality-high = ALTA
quality-very-high = MOLTO ALTA
# Switch: Spotify's own app plays the music. The other choice is RETROAMP.
play-with-spotify = APP SPOTIFY
# Switch: loud and quiet tracks play equally loud.
# Max 53
same-volume = STESSO VOLUME PER TUTTI I BRANI
# Switch: the next track starts without a pause.
# Max 53
no-gaps = NESSUNA PAUSA TRA I BRANI
# Switches: a track counts as played after that much of it.
# Max 4
percent-played = { $percent }%
# Switch: a track counts as played only when it has ended.
# Max 25
at-the-end = ALLA FINE
# Switch: The Beatles are sorted under B. The English article is meant, so keep "THE".
# Max 53
ignore-the = IGNORA “THE” INIZIALE
# Switch: everything that is saved in Spotify gets into the library by itself.
# Max 53
add-all-of-spotify = AGGIUNGI TUTTA LA MIA LIBRERIA SPOTIFY
# Switch: connects to Spotify by itself.
# Max 53
connect-at-start = CONNETTI ALL’AVVIO DI RETROAMP
# First line in the menu of languages: that of the computer. The others are ENGLISH, DEUTSCH and so on.
# Max 20
system-language = SISTEMA
# Switches for how large the store for music may be.
# Max 8
cache-size = { $size } GB
# How full the store for music is. It is in one line with both buttons after it, with at most 41 letters together, without the numbers.
cache-used = { $used } di { $limit } GB
# For { $used }, when it is less than that. Write the number as the language does, such as 0,1.
less-than-a-bit = meno di 0,1
cache-empty = Vuota
cache-clearing = Svuotamento…
# Buttons that delete the stored music: all of it, or what was stored in another quality than the one that is chosen now.
clear-all = SVUOTA TUTTO
clear-others = SVUOTA ALTRE QUALITÀ
# The Spotify account, in front of the button CONNECT or DISCONNECT.
# Max 24
account-connected = Connesso
# Max 24
account-not-connected = Non connesso
# Max 24
account-needs-permissions = Servono nuovi permessi
# The line at the bottom of the window.
# Max 76
saved-right-away = Ogni modifica viene salvata subito.
# The line at the bottom, when Spotify's own app plays.
# Max 76
spotify-app-plays = Suona l’app Spotify: qualità, pause e cache non si applicano.

## The menus at the top of the screen, as macOS words them

about-menu = Informazioni su Retroamp
preferences-menu = Preferenze…
hide-menu = Nascondi Retroamp
hide-others-menu = Nascondi altre
show-all-menu = Mostra tutte
quit-menu = Esci da Retroamp
file-menu = Archivio
info-menu = Ottieni informazioni
sync-menu = Sincronizza da Spotify
# Opens the window that takes over what was played from Last.fm.
importer-menu = Importa da Last.fm…
add-files-menu = Aggiungi file o cartelle locali…
export-menu = Esporta libreria…
# Replaces the library with a backup.
restore-menu = Ripristina libreria…
# Adds a backup to the library.
merge-menu = Unisci libreria…
edit-menu = Composizione
cut-menu = Taglia
copy-menu = Copia
paste-menu = Incolla
select-all-menu = Seleziona tutto
view-menu = Vista
# In View. In it are the names of the two programs, Retune and Retroamp, to switch between them.
player-menu = Player
controls-menu = Controlli
play-pause-menu = Riproduci/Pausa
previous-menu = Precedente
next-menu = Successivo
account-menu = Account
connect-menu = Connetti a Spotify…
disconnect-menu = Disconnetti da Spotify
# In the menu Account, only to read: how things are with the account.
status-looking = Ricerca dell’account…
status-permissions = Connesso, servono nuovi permessi
status-connected = Connesso
status-not-connected = Non connesso
window-menu = Finestra
minimize-menu = Contrai
close-menu = Chiudi
# The text of About Retroamp where the system has no window for that.
about-text = Retroamp, un piccolo player per Retune
ok-button = OK

## Restoring or merging a library, in windows of the system

# Name that is suggested for the file of an export. Keep ".json".
export-file-name = Libreria Retune.json
# Buttons of the window that chooses the file of a backup.
restore-button = Ripristina
merge-button = Unisci
# The question before everything is replaced, and what is below it.
replace-question = Sostituire la tua libreria?
replace-detail = { $count ->
    [one] Il backup ({ $count } brano, con le sue playlist e impostazioni) sostituirà la tua libreria. L’operazione non si può annullare.
   *[other] Il backup ({ $count } brani, con le sue playlist e impostazioni) sostituirà la tua libreria. L’operazione non si può annullare.
}
# Answers to the question.
replace-button = Sostituisci
cancel-button = Annulla

## Get Info: a window about one track

# Name of the window, in its title bar.
# Max 40
info-title = INFORMAZIONI
# Names in front of what is known about the track.
# Max 14
info-name = Nome
# Max 14
info-artist = Artista
# Max 14
info-album = Album
# The number of the track on the album.
# Max 14
info-track = N. traccia
# Max 14
info-genre = Genere
# How long it plays.
# Max 14
info-time = Durata
# When the album came out.
# Max 14
info-released = Uscita
# The kind of file, such as MP3.
# Max 14
info-kind = Tipo
# How often it was played.
# Max 14
info-plays = Riproduzioni
# Max 14
info-last-played = Ultimo ascolto
# When it was added to the library.
# Max 14
info-added = Aggiunto
# Why it is in the library, such as "Local file" or "Saved in Spotify".
# Max 14
info-from = Origine
# In front of "Plays only when you choose it".
# Max 14
info-skipped = Saltato
# Where the file is.
# Max 14
info-file = File
# Max 14
info-spotify-id = ID Spotify
# In front of "No. Save it to see more".
# Max 14
info-in-library = In libreria
# Below the others, in front of five stars.
# Max 13
info-rating = Valutazione
# After the stars, when the rating is that of the whole album.
# Max 24
info-album-rating = dell’album
# What stands after those names. The library has the genre { $genre }, and Spotify another one.
info-other-genre = { $genre } (per Spotify: { $original })
# The number of a track on an album with more than one disc.
# Max 49
info-on-disc = { $track } del disco { $disc }
# Max 49
info-skipped-why = Suona solo se lo scegli
# Max 49
info-not-in-library = No. Salvalo per vedere di più
# It was not played yet.
# Max 49
info-never = Mai
# Nobody knows when it was added.
# Max 49
info-unknown-date = Sconosciuta
# After "From". More than one of these can follow each other, with a comma between them.
from-file = File locale
from-saved-track = Salvato in Spotify
from-saved-album = Album salvato “{ $album }”
# It is no longer saved in Spotify, but stays in Retune.
from-retune = Conservato in Retune
from-unknown = Sincronizza da Spotify per vedere tutto

## The library window: names of tabs, lists and columns

# Tab with the user's own music. The other tab is SPOTIFY.
# Max 11
library-tab = LIBRERIA
# Headings in the list on the left. Below them are the views and playlists.
# Max 20
my-music = LA MIA MUSICA
# Max 20
playlists = PLAYLIST
# Views below MY MUSIC.
# Max 22
view-added = Aggiunti di recente
# Max 22
view-played = Ascoltati di recente
# Max 22
view-most = I più ascoltati
# Max 22
view-rated = Meglio valutati
# Max 22
view-never = Mai ascoltati
# Names of columns.
# Max 14
column-title = TITOLO
# Max 14
column-artist = ARTISTA
# Max 14
column-album = ALBUM
# Max 14
column-genre = GENERE
# Max 6
column-year = ANNO
# The number of the track on its album.
# Max 7
column-track = TRACCIA
# The number of the disc.
# Max 6
column-disc = DISCO
# How long the track plays.
# Max 6
column-time = DURATA
# How often it was played.
# Max 7
column-plays = ASCOLTI
# Five stars.
# Max 11
column-rating = VALUTAZIONE
# Max 14
column-last-played = ULTIMO ASCOLTO
# When it was added to the library.
# Max 14
column-added = AGGIUNTO
# The kind of file, such as MP3.
# Max 14
column-kind = TIPO
# Kilobits per second.
# Max 7
column-kbps = KBPS
# Name of the list of artists.
# Max 20
column-artists = ARTISTI
# Max 20
column-albums = ALBUM
# Name of the list of tracks, and of the column with how many tracks an artist or album has.
# Max 10
column-tracks = BRANI
# Name of the list of albums, singles and compilations of an artist.
# Max 20
column-release = USCITE
# Whether it is an album, a single or a compilation.
# Max 13
column-type = TIPO
# The first line of the lists of genres, artists and albums, which chooses all of them.
# Max 20
all-genres = { $count ->
    [one] Tutti ({ $count } genere)
   *[other] Tutti ({ $count } generi)
}
# Max 20
all-artists = { $count ->
    [one] Tutti ({ $count } artista)
   *[other] Tutti ({ $count } artisti)
}
# Max 20
all-albums = { $count ->
    [one] Tutti ({ $count } album)
   *[other] Tutti ({ $count } album)
}
# In the list of genres: the tracks that have none.
# Max 22
no-genre = Senza genere
# In the lists: the name of an artist or album is not known.
# Max 17
unknown = Sconosciuto
# Max 17
unknown-artist = Senza artista
# Max 17
unknown-album = Senza album

## The library window: the buttons at the bottom, about the selected line. All that are there at one time are in one line, so shorter is better

play-button = RIPRODUCI
# Puts it after what is already playing. Keep the plus.
add-button = + AGGIUNGI
# Opens the panel that chooses lists and columns.
columns-button = COLONNE
# Opens the selected album.
open-button = APRI
open-album-button = APRI ALBUM
open-artist-button = APRI ARTISTA
# Saves it in the user's library at Spotify, or takes it out again. PLAY, + ADD, SAVE TRACK, OPEN ALBUM and MORE can be there together, with at most 40 letters.
save-track-button = SALVA
remove-track-button = RIMUOVI
save-album-button = SALVA ALBUM
remove-album-button = RIMUOVI ALBUM
# Switch with a light: whether the user follows this artist on Spotify.
follow-switch = SEGUI
following-switch = SEGUI GIÀ
# Reads more of a long list.
more-button = ALTRO

## The library window: the panel that chooses lists and columns

# Headings in the panel.
# Max 13
lists-heading = ELENCHI
# Max 24
columns-heading = COLONNE
# Below the names of columns, of which some have a gold light, because the window is not wide enough for them.
# Max 53
no-room = Colonne dorate senza spazio. Fai clic per vederle.

## The library window: messages next to the buttons at the bottom

# Someone wants to play something that is on Spotify.
says-connect-to-play = Connetti Spotify per riprodurlo
says-added-to-queue = { $count ->
    [one] { $count } brano aggiunto a “{ now-playing }”
   *[other] { $count } brani aggiunti a “{ now-playing }”
}
says-track-saved = Brano salvato
says-track-removed = Brano rimosso
says-album-saved = Album salvato
says-album-removed = Album rimosso
# { $name } is an artist on Spotify.
says-following = Ora segui { $name }
says-not-following = Non segui più { $name }
# The list on the left has a line "Connect again" for this.
says-connect-to-follow = Per seguire, scegli “{ connect-again }” a sinistra
says-type-first = Prima scrivi cosa cercare
says-paste-id-first = Prima incolla il Client ID
# The address is on the clipboard.
says-address-copied = Copiato. Incollalo sul sito di Spotify.
says-waiting-for-browser = In attesa di Spotify nel browser…
says-searching = Ricerca…
# How many of all there are the list has so far, such as "20 of 214 tracks".
some-artists = { $shown } di { $count ->
    [one] { $count } artista
   *[other] { $count } artisti
}
some-albums = { $shown } di { $count ->
    [one] { $count } album
   *[other] { $count } album
}
some-tracks = { $shown } di { $count ->
    [one] { $count } brano
   *[other] { $count } brani
}
some-releases = { $shown } di { $count }

## The library window: the Spotify tab

# Button next to the field to search in.
# Max 14
search-button = CERCA
# In the empty list, before the first search. SEARCH is that button.
# Max 74
search-hint = Scrivi un nome qui sopra, poi fai clic su { search-button }.
# Headings in the list on the left. Below the first is what the user searched for, and below the second the artists that they follow.
# Max 20
searches = RICERCHE
# Max 20
following = SEGUITI
# A line below FOLLOWING that connects the account again, because Spotify wants another permission.
# Max 22
connect-again = Riconnetti
# Goes back to the last page. Keep the arrow.
# Max 10
back-button = ◂ INDIETRO
# On the page of an artist: how many albums, singles and compilations there are, and how many of them the user has.
# Max 50
releases = { $count ->
    [one] { $count } uscita
   *[other] { $count } uscite
}
# Max 50
releases-and-mine = { releases }, { $mine } nella tua libreria
# In a list of releases: what kind it is.
# Max 13
type-album = Album
# Max 13
type-single = Singolo
# Max 13
type-compilation = Compilation
# The kind of a file, such as "MPEG audio file" or "Apple Lossless audio file".
kind-of-file = File audio { $format }
# In a narrow column: the track is in the user's library.
# Max 8
saved-mark = MIO

## The library window: connecting Spotify, in four steps

# Heading.
# Max 60
connect-heading = CONNETTI SPOTIFY PER INIZIARE
# "App" is an entry that every user makes on Spotify's site for developers. It costs nothing.
# Max 83
connect-step-1 = 1. Crea la tua app gratuita sul sito di Spotify.
# "Web API" and "Redirect URI" are what Spotify's site calls them, in English only. An address with 30 letters follows. Keep the spaces, which put it below the text of step 1.
# Max 53
connect-step-1-details = { "   " }Scegli “Web API”. Redirect URI: { $address }
# Opens Spotify's site in the browser.
# Max 22
open-site-button = APRI IL SITO
# Copies that address.
# Max 22
copy-address-button = COPIA L’URI
# "Client ID" is what Spotify's site calls it.
# Max 83
connect-step-2 = 2. Incolla qui il suo Client ID.
# Max 11
paste-button = INCOLLA
# Max 83
connect-step-3 = 3. Consenti Retune nel browser, poi torna qui.
# The line at the bottom. Spotify Premium is what one pays for.
# Max 100
connect-note = Non connesso. Per riprodurre serve Spotify Premium.
# Heading, after the account is connected: one permission is still missing.
# Max 60
allow-heading = ANCORA UN PASSO
# Max 98
allow-why = Spotify chiede ancora una volta prima che Retune possa riprodurre musica.
# Max 98
allow-how = Consentilo nel browser, poi torna qui.
# Opens that page of Spotify.
# Max 22
allow-button = CONSENTI RIPRODUZIONE
# Goes on without it for now.
# Max 22
later-button = PIÙ TARDI

## What Retune itself reports, about reading the library from Spotify. Max does not apply: these scroll through the display of the player

nothing-to-review = Non c’è nulla da controllare.
review-expired = L’elenco da controllare è cambiato nel frattempo. Riaprilo.
sync-failed = Retune non è riuscito a sincronizzare Spotify; la tua libreria non è cambiata. Forse la rete blocca Spotify. Prova un’altra rete o una VPN, poi sincronizza di nuovo.
# What is read right now.
syncing-tracks = Sincronizzazione dei brani salvati…
syncing-albums = Sincronizzazione degli album salvati…
syncing-shows = Sincronizzazione dei podcast salvati…
syncing-episodes = Sincronizzazione degli episodi salvati…
syncing-audiobooks = Sincronizzazione degli audiolibri salvati…
saving-library = Salvataggio della libreria…
synced-without-genres = Importato senza generi (limite di richieste di Spotify): i generi verranno completati in una prossima sincronizzazione.
# Only a part of the library could be read. { $next } is one of the three sentences below.
sync-partial = Importazione parziale. { $next }
# The same, with how far each part got, such as "2 of 5 albums, podcasts pending".
sync-partial-progress = Importazione parziale ({ $progress }). { $next }
# { $time } is a time, such as "14:30" or "29 Dec 2026, 14:30".
partial-goes-on = Ripresa automatica: { $time }.
# "Development Mode" is what Spotify calls the limits for apps of one's own.
partial-quota = La quota della Development Mode di Spotify è esaurita. Sincronizza di nuovo quando Spotify la azzera.
# { sync-menu } is the item in the menu File.
partial-later = Per completarla, scegli più tardi { file-menu } > { sync-menu }.
# One part in { $progress }: how many were read of how many.
progress-of = { $done } di { $total } { $section ->
    [albums] album
    [shows] podcast
    [episodes] { $total ->
        [one] episodio
       *[other] episodi
    }
    [audiobooks] { $total ->
        [one] audiolibro
       *[other] audiolibri
    }
   *[tracks] { $total ->
        [one] brano
       *[other] brani
    }
}
# One part in { $progress }: it has not begun.
progress-pending = { $section ->
    [albums] album in attesa
    [shows] podcast in attesa
    [episodes] episodi in attesa
    [audiobooks] audiolibri in attesa
   *[tracks] brani in attesa
}

## What Retune itself reports, about Spotify and playing. The display of the player scrolls, but the library window cuts off what is longer than about 45 letters, so shorter is better

client-id-missing = Manca il Client ID di Spotify
connection-changed = Account Spotify cambiato. Riprova
sign-in-running = Spotify ti aspetta già nel browser
# { $port } is a number that programs talk through.
sign-in-port-taken = Un altro programma usa la porta { $port }
sign-in-timed-out = Nessuna risposta nel browser
# The user or Spotify said no in the browser.
sign-in-denied = Spotify non è stato consentito
sign-in-failed = Connessione a Spotify non riuscita
sign-in-expired = Spotify disconnesso. Riconnettiti
# Playing was allowed for another account than the connected one.
account-mismatch = Era un altro account Spotify. Riprova
permissions-missing = Riconnetti Spotify: servono nuovi permessi
browser-not-opened = Il browser non si è aperto
# The sign-in is kept in the safe place of the system for passwords.
sign-in-inaccessible = Dati di accesso Spotify non leggibili
spotify-unreachable = Spotify non è raggiungibile
spotify-unavailable = Spotify ha un problema. Riprova più tardi
# Spotify allows only so many questions in a time.
spotify-limited = Spotify chiede di aspettare
spotify-limited-until = Spotify chiede di aspettare. Ripresa: { $time }
quota-used-up = Quota di Spotify esaurita
quota-used-up-until = Quota di Spotify esaurita. Ripresa: { $time }
# { $status } is a number such as 403.
spotify-refused = Spotify ha rifiutato (HTTP { $status })
# A change, such as saving an album, may have reached Spotify or not.
change-uncertain = Controlla in Spotify se ha funzionato
playback-rejected = Per riprodurre serve Spotify Premium
playback-reauthorized = Spotify ora può suonare. Riprova
# Retroamp cannot play music from Spotify by itself.
built-in-unavailable = Retroamp ora non può riprodurre Spotify
built-in-restarting = Riavvio del player…
built-in-stopped = Il player si è fermato all’improvviso
file-playback-unavailable = Ora non si possono riprodurre file
# When Spotify's own app is to play.
no-spotify-device = Prima apri l’app Spotify
no-audio-device = In pausa: nessun dispositivo audio
audiobooks-unsupported = Audiolibri non ancora riproducibili
# { $name } is a track. The next one plays.
track-unavailable = Non disponibile: { $name }
nothing-playing = Non suona niente
no-track-chosen = Scegli un brano da riprodurre
nothing-to-play = Non c’è nulla da riprodurre
# "Enabled" is what tracks are that are not skipped.
no-enabled-track = Tutti questi brani vengono saltati
file-not-in-library = Questo file non è nella libreria
queue-changed = “{ now-playing }” è cambiato. Riprova
playlist-changed = La playlist è cambiata. Riprova
library-changed = La libreria è cambiata. Riprova
playlist-not-found = Questa playlist non c’è più
playback-replaced = Ora suona qualcos’altro
playback-stopped = La riproduzione è stata fermata
spotify-was-disconnected = Spotify è stato disconnesso
playback-not-started = La riproduzione non è partita
# { $cause } is another of these texts. The volume is saved, but the player does not follow it yet.
volume-not-applied = Volume salvato, ma non applicato: { $cause }
repeat-not-applied = Ripeti salvato, ma non applicato: { $cause }
# What played before does not go on.
playback-not-resumed = Impossibile continuare: { $cause }

## What Retune itself reports, about the library. As short as those about Spotify

change-not-saved = Impossibile salvare la modifica
# Files may be damaged after restoring a backup went wrong. Nothing can be saved until then.
recovery-required = Riavvia Retroamp per riparare la libreria
# A sync or an import is changing it.
library-busy = La libreria è occupata. Riprova tra poco
track-not-in-library = Questo brano non è più nella libreria
import-running = Si stanno già aggiungendo file
# { $file } is the name of the first one.
files-not-added = { $count ->
    [one] Impossibile aggiungere { $file }
   *[other] { $count } file non aggiunti, tra cui { $file }
}
# Someone removes a track, but nothing was ever synced.
sync-before-removing = Prima sincronizza da Spotify

## What Retune itself reports, about Last.fm, files and starting. As short as those about Spotify

lastfm-storage-failed = Last.fm spento: riavvia Retroamp
lastfm-rejected = Last.fm rifiuta questa versione di Retroamp
lastfm-unreachable = Last.fm ha un problema. Riprova più tardi
lastfm-refused = Last.fm ha rifiutato
lastfm-sign-in-expired = Last.fm ha aspettato troppo. Riconnettiti
lastfm-sign-in-replaced = Accesso a Last.fm annullato
lastfm-sign-in-failed = Connessione a Last.fm non riuscita
importer-not-responding = Prima chiudi la finestra dell’importazione
importer-not-opened = L’importazione non si è aperta
program-not-installed = Non installato accanto a Retroamp: { $program }
program-not-started = Impossibile avviare { $program }
player-already-opening = Si sta già aprendo un altro player
folder-in-use = Un altro Retune usa { $folder }
data-not-loaded = Impossibile leggere i dati di Retune
library-damaged = La libreria era danneggiata ed è vuota. Quella vecchia è in { $file }
spotify-sign-in-damaged = Accesso a Spotify danneggiato. Riconnettiti
spotify-library-not-loaded = Impossibile caricare la musica di Spotify
backup-not-written = Impossibile scrivere il backup
backup-not-read = Impossibile leggere il backup
backup-invalid = Non è un backup, o è danneggiato
backup-unsupported = Backup di un’altra versione di Retune
cache-not-cleared = Impossibile svuotare la cache audio
list-comma = { ", " }
