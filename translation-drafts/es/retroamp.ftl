### Everything that Retroamp says, in English. The other languages translate this.
###
### The comment above a text says where it is, for whoever translates it. "Max 9"
### is the number of letters that its place has room for, whatever the language,
### without those of the values in it. A test checks them. Without one the place grows, or the end is cut off with
### an ellipsis.

## Now and then, in several windows

# Button that starts to connect an account, or connects it again.
# Max 22
connect-button = CONECTAR
# Button that disconnects the account.
disconnect-button = DESCONECTAR
# In place of a list or number that is still being read.
loading = Cargando…
# How many tracks a list has.
# Max 14
tracks = { $count ->
    [one] { $count } canción
   *[other] { $count } canciones
}
# At the end of a list: how many tracks, and how long they play, such as "7 tracks, 35:50".
tracks-and-length = { tracks }, { $length }
# How long a list plays when it is more than an hour, such as "2h 05m". Minutes always have two digits.
hours-and-minutes = { $hours } h { $minutes } min
# A list or column of the user's own playlists cannot be opened, because Spotify keeps its tracks to itself.
playlist-not-shared = Spotify no comparte las canciones de esta playlist
# In the column of when a track was played or added.
# Max 14
today = Hoy
# Max 14
yesterday = Ayer

## The player: the small main window

# In the display of the empty player, which has no music at all and no Spotify account.
# Max 33
suggest-connecting = Conecta Spotify para empezar
# In the display of the empty player: "ML" is what is written on the button that opens the library. Keep ML.
# Max 33
suggest-finding = Busca música con ML
# In the display of the player while nothing plays.
# Max 33
suggest-playing = Inicia la reproducción
# In the display while someone drags the position in the track, such as "Seek to 1:05 / 3:20".
seek-to = Ir a { $time } / { $length }
# In the display while someone drags the volume.
volume-percent = Volumen: { $percent } %
# Below the display, with the volume from 0 to 100.
# Max 8
volume-short = VOL { $percent }
# Below the display: what plays is a file on this computer. The same place says SPOTIFY for the others.
# Max 10
playing-local = LOCAL
# Below the display: how good the sound of the track is, in kilobits per second.
# Max 11
bitrate = { $rate } kbps
# Switch with a light that plays the tracks in random order.
# Max 9
shuffle-switch = ALEATORIO
# Switch with a light that plays all tracks again and again.
# Max 8
repeat-switch = REPETIR
# The same switch, when it repeats only the one track. "REP" is short for REPEAT.
# Max 8
repeat-one-switch = REP. 1
# Button of the system's window that chooses files and folders to add to the library.
add-files-button = Añadir

## Messages that scroll through the display of the player for a few seconds

# Spotify wants another permission before Retroamp may play. The library opens and shows how.
says-allow-playing = Spotify necesita otro OK para reproducir
says-adding = Añadiendo música…
says-added = { $count ->
    [one] { $count } canción añadida
   *[other] { $count } canciones añadidas
}
# After someone wants something that needs a Spotify account.
says-connect-spotify-first = Primero conecta Spotify
# Spotify's page is open in the web browser, and the user goes on there.
says-continue-in-browser = Continúa en tu navegador
says-spotify-connected = Spotify conectado
says-spotify-disconnected = Spotify desconectado
# The importer is a window of its own that takes over what was played from Last.fm.
says-opening-importer = Abriendo la importación de Last.fm…
says-importer-open = La importación de Last.fm está abierta
# Sync: reading the user's library from Spotify.
says-syncing = Sincronizando con Spotify…
says-syncing-already = Spotify ya se está sincronizando
# Spotify allows only so many questions in a time.
says-sync-waits = Spotify pide esperar. La sincronización seguirá más tarde
says-synced = Biblioteca de Spotify sincronizada
# { $file } is the name of the file.
says-exported = Biblioteca exportada a { $file }
# All music and settings now are those of a backup.
says-restored = { $count ->
    [one] Biblioteca restaurada: { $count } canción
   *[other] Biblioteca restaurada: { $count } canciones
}
# The music of a backup was added to the library.
says-merged = { $count ->
    [one] Copia de { $count } canción fusionada
   *[other] Copia de { $count } canciones fusionada
}
# Someone asks for information while no track is selected.
says-select-first = Primero selecciona una canción

## The playlist, below the player

# Name of the list of what is playing, on the button that chooses another list.
# Max 33
now-playing = Reproduciendo ahora
# Name of the list of the whole library. It is also the first of the views in the library window.
# Max 22
all-music = Toda la música
# Next to that button while the lists to choose from are shown.
# Max 30
choose-a-list = Elige una lista

## Last.fm, a strip below the player. Scrobbling is what Last.fm calls noting what someone plays

# The line about the account. All of them start with "Last.fm:".
# Max 64
lastfm-loading = Last.fm: cargando…
# The user has to agree on the page of Last.fm that is open in the browser.
# Max 64
lastfm-allow = Last.fm: permite Retune en tu navegador
# Max 64
lastfm-signed-out = Last.fm: sesión cerrada, vuelve a conectar
# This copy of the program cannot use Last.fm.
# Max 64
lastfm-not-available = Last.fm: no disponible
# Max 64
lastfm-not-connected = Last.fm: no conectado
# { $name } is the name of the account, with at most 15 letters.
# Max 49
lastfm-scrobbling = Last.fm: scrobbles como { $name }
# Max 49
lastfm-connected = Last.fm: conectado como { $name }, sin scrobbles
# Switch with a light: whether what plays is noted at Last.fm.
scrobble-switch = SCROBBLE
# Messages in the display of the player.
says-lastfm-connected = Last.fm conectado
says-connect-lastfm-first = Primero conecta Last.fm

## The preferences

# Name of the window, in its title bar.
# Max 40
preferences-title = PREFERENCIAS
# Headings of the two parts.
# Max 30
audio-heading = AUDIO
# Max 30
library-heading = BIBLIOTECA
# Names in front of the switches. Quality is that of the sound from Spotify.
# Max 17
quality-label = Calidad
# Which program plays the music of Spotify: Retroamp or Spotify's own app.
# Max 17
play-with-label = Reproducir con
# Max 17
volume-label = Volumen
# In front of the switch NO GAPS BETWEEN TRACKS.
# Max 17
albums-label = Álbumes
# In front of how much of a track has to be played to count: 50%, 75%, 90% or AT THE END.
# Max 17
counts-label = Contar como oída
# In front of how large the store for music from Spotify may be, such as 5 GB.
# Max 17
cache-label = Caché de audio
# Max 17
sorting-label = Orden
# Max 17
account-label = Cuenta
# In front of the menu that chooses the language.
# Max 17
language-label = Idioma
# Switches for the quality. All three are in one line, with at most 45 letters together.
quality-normal = NORMAL
quality-high = ALTA
quality-very-high = MUY ALTA
# Switch: Spotify's own app plays the music. The other choice is RETROAMP.
play-with-spotify = APP DE SPOTIFY
# Switch: loud and quiet tracks play equally loud.
# Max 53
same-volume = MISMO VOLUMEN PARA TODAS LAS CANCIONES
# Switch: the next track starts without a pause.
# Max 53
no-gaps = SIN PAUSAS ENTRE CANCIONES
# Switches: a track counts as played after that much of it.
# Max 4
percent-played = { $percent } %
# Switch: a track counts as played only when it has ended.
# Max 25
at-the-end = AL FINAL
# Switch: The Beatles are sorted under B. The English article is meant, so keep "THE".
# Max 53
ignore-the = IGNORAR “THE” AL PRINCIPIO
# Switch: everything that is saved in Spotify gets into the library by itself.
# Max 53
add-all-of-spotify = AÑADIR TODA MI BIBLIOTECA DE SPOTIFY
# Switch: connects to Spotify by itself.
# Max 53
connect-at-start = CONECTAR AL ABRIR RETROAMP
# First line in the menu of languages: that of the computer. The others are ENGLISH, DEUTSCH and so on.
# Max 20
system-language = SISTEMA
# Switches for how large the store for music may be.
# Max 8
cache-size = { $size } GB
# How full the store for music is. It is in one line with both buttons after it, with at most 41 letters together, without the numbers.
cache-used = { $used } de { $limit } GB
# For { $used }, when it is less than that. Write the number as the language does, such as 0,1.
less-than-a-bit = menos de 0,1
cache-empty = Vacía
cache-clearing = Vaciando…
# Buttons that delete the stored music: all of it, or what was stored in another quality than the one that is chosen now.
clear-all = VACIAR TODO
clear-others = VACIAR OTRAS CALIDADES
# The Spotify account, in front of the button CONNECT or DISCONNECT.
# Max 24
account-connected = Conectado
# Max 24
account-not-connected = No conectado
# Max 24
account-needs-permissions = Faltan permisos
# The line at the bottom of the window.
# Max 76
saved-right-away = Cada cambio se guarda al momento.
# The line at the bottom, when Spotify's own app plays.
# Max 76
spotify-app-plays = Suena la app de Spotify: calidad, pausas y caché no se aplican.

## The menus at the top of the screen, as macOS words them

about-menu = Acerca de Retroamp
preferences-menu = Preferencias…
hide-menu = Ocultar Retroamp
hide-others-menu = Ocultar otros
show-all-menu = Mostrar todo
quit-menu = Salir de Retroamp
file-menu = Archivo
info-menu = Obtener información
sync-menu = Sincronizar desde Spotify
# Opens the window that takes over what was played from Last.fm.
importer-menu = Importar de Last.fm…
add-files-menu = Añadir archivos o carpetas locales…
export-menu = Exportar biblioteca…
# Replaces the library with a backup.
restore-menu = Restaurar biblioteca…
# Adds a backup to the library.
merge-menu = Fusionar biblioteca…
edit-menu = Edición
cut-menu = Cortar
copy-menu = Copiar
paste-menu = Pegar
select-all-menu = Seleccionar todo
view-menu = Visualización
# In View. In it are the names of the two programs, Retune and Retroamp, to switch between them.
player-menu = Reproductor
controls-menu = Controles
play-pause-menu = Reproducir/Pausa
previous-menu = Anterior
next-menu = Siguiente
account-menu = Cuenta
connect-menu = Conectar con Spotify…
disconnect-menu = Desconectar de Spotify
# In the menu Account, only to read: how things are with the account.
status-looking = Buscando la cuenta…
status-permissions = Conectado, faltan permisos nuevos
status-connected = Conectado
status-not-connected = No conectado
window-menu = Ventana
minimize-menu = Minimizar
close-menu = Cerrar
# The text of About Retroamp where the system has no window for that.
about-text = Retroamp, un pequeño reproductor para Retune
ok-button = OK

## Restoring or merging a library, in windows of the system

# Name that is suggested for the file of an export. Keep ".json".
export-file-name = Biblioteca de Retune.json
# Buttons of the window that chooses the file of a backup.
restore-button = Restaurar
merge-button = Fusionar
# The question before everything is replaced, and what is below it.
replace-question = ¿Sustituir tu biblioteca?
replace-detail = { $count ->
    [one] La copia de seguridad ({ $count } canción, con sus playlists y ajustes) sustituirá a tu biblioteca. No se puede deshacer.
   *[other] La copia de seguridad ({ $count } canciones, con sus playlists y ajustes) sustituirá a tu biblioteca. No se puede deshacer.
}
# Answers to the question.
replace-button = Sustituir
cancel-button = Cancelar

## Get Info: a window about one track

# Name of the window, in its title bar.
# Max 40
info-title = INFORMACIÓN
# Names in front of what is known about the track.
# Max 14
info-name = Nombre
# Max 14
info-artist = Artista
# Max 14
info-album = Álbum
# The number of the track on the album.
# Max 14
info-track = N.º de pista
# Max 14
info-genre = Género
# How long it plays.
# Max 14
info-time = Duración
# When the album came out.
# Max 14
info-released = Lanzamiento
# The kind of file, such as MP3.
# Max 14
info-kind = Tipo
# How often it was played.
# Max 14
info-plays = Reproducciones
# Max 14
info-last-played = Última vez
# When it was added to the library.
# Max 14
info-added = Añadida
# Why it is in the library, such as "Local file" or "Saved in Spotify".
# Max 14
info-from = Origen
# In front of "Plays only when you choose it".
# Max 14
info-skipped = Omitida
# Where the file is.
# Max 14
info-file = Archivo
# Max 14
info-spotify-id = ID de Spotify
# In front of "No. Save it to see more".
# Max 14
info-in-library = Biblioteca
# Below the others, in front of five stars.
# Max 13
info-rating = Valoración
# After the stars, when the rating is that of the whole album.
# Max 24
info-album-rating = del álbum
# What stands after those names. The library has the genre { $genre }, and Spotify another one.
info-other-genre = { $genre } (Spotify: { $original })
# The number of a track on an album with more than one disc.
# Max 49
info-on-disc = { $track } del disco { $disc }
# Max 49
info-skipped-why = Solo suena si la eliges
# Max 49
info-not-in-library = No. Guárdala para ver más
# It was not played yet.
# Max 49
info-never = Nunca
# Nobody knows when it was added.
# Max 49
info-unknown-date = Desconocida
# After "From". More than one of these can follow each other, with a comma between them.
from-file = Archivo local
from-saved-track = Guardada en Spotify
from-saved-album = Álbum guardado “{ $album }”
# It is no longer saved in Spotify, but stays in Retune.
from-retune = Conservada en Retune
from-unknown = Sincroniza desde Spotify para ver todo

## The library window: names of tabs, lists and columns

# Tab with the user's own music. The other tab is SPOTIFY.
# Max 11
library-tab = BIBLIOTECA
# Headings in the list on the left. Below them are the views and playlists.
# Max 20
my-music = MI MÚSICA
# Max 20
playlists = PLAYLISTS
# Views below MY MUSIC.
# Max 22
view-added = Añadidas hace poco
# Max 22
view-played = Escuchadas hace poco
# Max 22
view-most = Más escuchadas
# Max 22
view-rated = Mejor valoradas
# Max 22
view-never = Nunca escuchadas
# Names of columns.
# Max 14
column-title = NOMBRE
# Max 14
column-artist = ARTISTA
# Max 14
column-album = ÁLBUM
# Max 14
column-genre = GÉNERO
# Max 6
column-year = AÑO
# The number of the track on its album.
# Max 7
column-track = PISTA
# The number of the disc.
# Max 6
column-disc = DISCO
# How long the track plays.
# Max 6
column-time = TIEMPO
# How often it was played.
# Max 7
column-plays = VECES
# Five stars.
# Max 11
column-rating = VALORACIÓN
# Max 14
column-last-played = ÚLTIMA VEZ
# When it was added to the library.
# Max 14
column-added = AÑADIDA
# The kind of file, such as MP3.
# Max 14
column-kind = TIPO
# Kilobits per second.
# Max 7
column-kbps = KBPS
# Name of the list of artists.
# Max 20
column-artists = ARTISTAS
# Max 20
column-albums = ÁLBUMES
# Name of the list of tracks, and of the column with how many tracks an artist or album has.
# Max 10
column-tracks = CANCIONES
# Name of the list of albums, singles and compilations of an artist.
# Max 20
column-release = LANZAMIENTOS
# Whether it is an album, a single or a compilation.
# Max 13
column-type = TIPO
# The first line of the lists of genres, artists and albums, which chooses all of them.
# Max 20
all-genres = { $count ->
    [one] Todos ({ $count } género)
   *[other] Todos ({ $count } géneros)
}
# Max 20
all-artists = { $count ->
    [one] Todos ({ $count } artista)
   *[other] Todos ({ $count } artistas)
}
# Max 20
all-albums = { $count ->
    [one] Todos ({ $count } álbum)
   *[other] Todos ({ $count } álbumes)
}
# In the list of genres: the tracks that have none.
# Max 22
no-genre = Sin género
# In the lists: the name of an artist or album is not known.
# Max 17
unknown = Desconocido
# Max 17
unknown-artist = Sin artista
# Max 17
unknown-album = Sin álbum

## The library window: the buttons at the bottom, about the selected line. All that are there at one time are in one line, so shorter is better

play-button = REPRODUCIR
# Puts it after what is already playing. Keep the plus.
add-button = + AÑADIR
# Opens the panel that chooses lists and columns.
columns-button = COLUMNAS
# Opens the selected album.
open-button = ABRIR
open-album-button = VER ÁLBUM
open-artist-button = VER ARTISTA
# Saves it in the user's library at Spotify, or takes it out again. PLAY, + ADD, SAVE TRACK, OPEN ALBUM and MORE can be there together, with at most 40 letters.
save-track-button = GUARDAR
remove-track-button = QUITAR
save-album-button = GUARDAR ÁLBUM
remove-album-button = QUITAR ÁLBUM
# Switch with a light: whether the user follows this artist on Spotify.
follow-switch = SEGUIR
following-switch = SIGUIENDO
# Reads more of a long list.
more-button = MÁS

## The library window: the panel that chooses lists and columns

# Headings in the panel.
# Max 13
lists-heading = LISTAS
# Max 24
columns-heading = COLUMNAS
# Below the names of columns, of which some have a gold light, because the window is not wide enough for them.
# Max 53
no-room = Las columnas doradas no caben. Haz clic para verlas.

## The library window: messages next to the buttons at the bottom

# Someone wants to play something that is on Spotify.
says-connect-to-play = Conecta Spotify para reproducir esto
says-added-to-queue = { $count ->
    [one] { $count } canción añadida a “{ now-playing }”
   *[other] { $count } canciones añadidas a “{ now-playing }”
}
says-track-saved = Canción guardada
says-track-removed = Canción quitada
says-album-saved = Álbum guardado
says-album-removed = Álbum quitado
# { $name } is an artist on Spotify.
says-following = Ahora sigues a { $name }
says-not-following = Ya no sigues a { $name }
# The list on the left has a line "Connect again" for this.
says-connect-to-follow = Para seguir, elige “{ connect-again }” a la izquierda
says-type-first = Primero escribe qué buscar
says-paste-id-first = Primero pega el Client ID
# The address is on the clipboard.
says-address-copied = Copiado. Pégalo en el sitio de Spotify.
says-waiting-for-browser = Esperando a Spotify en tu navegador…
says-searching = Buscando…
# How many of all there are the list has so far, such as "20 of 214 tracks".
some-artists = { $shown } de { $count ->
    [one] { $count } artista
   *[other] { $count } artistas
}
some-albums = { $shown } de { $count ->
    [one] { $count } álbum
   *[other] { $count } álbumes
}
some-tracks = { $shown } de { $count ->
    [one] { $count } canción
   *[other] { $count } canciones
}
some-releases = { $shown } de { $count }

## The library window: the Spotify tab

# Button next to the field to search in.
# Max 14
search-button = BUSCAR
# In the empty list, before the first search. SEARCH is that button.
# Max 74
search-hint = Escribe un nombre arriba y haz clic en { search-button }.
# Headings in the list on the left. Below the first is what the user searched for, and below the second the artists that they follow.
# Max 20
searches = BÚSQUEDAS
# Max 20
following = SIGUIENDO
# A line below FOLLOWING that connects the account again, because Spotify wants another permission.
# Max 22
connect-again = Volver a conectar
# Goes back to the last page. Keep the arrow.
# Max 10
back-button = ◂ VOLVER
# On the page of an artist: how many albums, singles and compilations there are, and how many of them the user has.
# Max 50
releases = { $count ->
    [one] { $count } lanzamiento
   *[other] { $count } lanzamientos
}
# Max 50
releases-and-mine = { releases }, { $mine } en tu biblioteca
# In a list of releases: what kind it is.
# Max 13
type-album = Álbum
# Max 13
type-single = Single
# Max 13
type-compilation = Recopilatorio
# The kind of a file, such as "MPEG audio file" or "Apple Lossless audio file".
kind-of-file = Archivo de audio { $format }
# In a narrow column: the track is in the user's library.
# Max 8
saved-mark = MÍA

## The library window: connecting Spotify, in four steps

# Heading.
# Max 60
connect-heading = CONECTA SPOTIFY PARA EMPEZAR
# "App" is an entry that every user makes on Spotify's site for developers. It costs nothing.
# Max 83
connect-step-1 = 1. Crea tu propia app gratuita en el sitio de Spotify.
# "Web API" and "Redirect URI" are what Spotify's site calls them, in English only. An address with 30 letters follows. Keep the spaces, which put it below the text of step 1.
# Max 53
connect-step-1-details = { "   " }Elige “Web API”. Redirect URI: { $address }
# Opens Spotify's site in the browser.
# Max 22
open-site-button = ABRIR EL SITIO
# Copies that address.
# Max 22
copy-address-button = COPIAR LA URI
# "Client ID" is what Spotify's site calls it.
# Max 83
connect-step-2 = 2. Pega aquí su Client ID.
# Max 11
paste-button = PEGAR
# Max 83
connect-step-3 = 3. Permite Retune en el navegador y vuelve aquí.
# The line at the bottom. Spotify Premium is what one pays for.
# Max 100
connect-note = No conectado. Para reproducir se necesita Spotify Premium.
# Heading, after the account is connected: one permission is still missing.
# Max 60
allow-heading = UN PASO MÁS
# Max 98
allow-why = Spotify vuelve a preguntar antes de que Retune pueda reproducir música.
# Max 98
allow-how = Permítelo en el navegador y vuelve aquí.
# Opens that page of Spotify.
# Max 22
allow-button = PERMITIR REPRODUCIR
# Goes on without it for now.
# Max 22
later-button = MÁS TARDE

## What Retune itself reports, about reading the library from Spotify. Max does not apply: these scroll through the display of the player

nothing-to-review = No hay nada que revisar.
review-expired = La lista de revisión ha cambiado mientras tanto. Vuelve a abrirla.
sync-failed = Retune no ha podido sincronizar Spotify; tu biblioteca no ha cambiado. Puede que la red esté bloqueando Spotify. Prueba con otra red o una VPN y vuelve a sincronizar.
# What is read right now.
syncing-tracks = Sincronizando canciones guardadas…
syncing-albums = Sincronizando álbumes guardados…
syncing-shows = Sincronizando podcasts guardados…
syncing-episodes = Sincronizando episodios guardados…
syncing-audiobooks = Sincronizando audiolibros guardados…
saving-library = Guardando la biblioteca…
synced-without-genres = Importado sin géneros (límite de solicitudes de Spotify): los géneros se completarán en una próxima sincronización.
# Only a part of the library could be read. { $next } is one of the three sentences below.
sync-partial = Importación parcial. { $next }
# The same, with how far each part got, such as "2 of 5 albums, podcasts pending".
sync-partial-progress = Importación parcial ({ $progress }). { $next }
# { $time } is a time, such as "14:30" or "29 Dec 2026, 14:30".
partial-goes-on = Reanudación automática: { $time }.
# "Development Mode" is what Spotify calls the limits for apps of one's own.
partial-quota = Se ha agotado la cuota del Development Mode de Spotify. Vuelve a sincronizar cuando Spotify la restablezca.
# { sync-menu } is the item in the menu File.
partial-later = Para terminar, elige más tarde { file-menu } > { sync-menu }.
# One part in { $progress }: how many were read of how many.
progress-of = { $done } de { $total } { $section ->
    [albums] { $total ->
        [one] álbum
       *[other] álbumes
    }
    [shows] { $total ->
        [one] podcast
       *[other] podcasts
    }
    [episodes] { $total ->
        [one] episodio
       *[other] episodios
    }
    [audiobooks] { $total ->
        [one] audiolibro
       *[other] audiolibros
    }
   *[tracks] { $total ->
        [one] canción
       *[other] canciones
    }
}
# One part in { $progress }: it has not begun.
progress-pending = { $section ->
    [albums] álbumes pendientes
    [shows] podcasts pendientes
    [episodes] episodios pendientes
    [audiobooks] audiolibros pendientes
   *[tracks] canciones pendientes
}

## What Retune itself reports, about Spotify and playing. The display of the player scrolls, but the library window cuts off what is longer than about 45 letters, so shorter is better

client-id-missing = Falta el Client ID de Spotify
connection-changed = La cuenta de Spotify cambió. Reintenta
sign-in-running = Ya se espera a Spotify en tu navegador
# { $port } is a number that programs talk through.
sign-in-port-taken = Otro programa usa el puerto { $port }
sign-in-timed-out = Nadie respondió en el navegador
# The user or Spotify said no in the browser.
sign-in-denied = Spotify no se ha permitido
sign-in-failed = No se ha podido conectar con Spotify
sign-in-expired = Sesión de Spotify cerrada. Vuelve a conectar
# Playing was allowed for another account than the connected one.
account-mismatch = Era otra cuenta de Spotify. Reintenta
permissions-missing = Vuelve a conectar Spotify: faltan permisos
browser-not-opened = El navegador no se ha abierto
# The sign-in is kept in the safe place of the system for passwords.
sign-in-inaccessible = No se puede leer ni guardar la sesión
spotify-unreachable = No se puede contactar con Spotify
spotify-unavailable = Spotify tiene un problema. Prueba más tarde
# Spotify allows only so many questions in a time.
spotify-limited = Spotify pide esperar
spotify-limited-until = Spotify pide esperar. Reanudación: { $time }
quota-used-up = Cuota de Spotify agotada
quota-used-up-until = Cuota de Spotify agotada. Reanudación: { $time }
# { $status } is a number such as 403.
spotify-refused = Spotify lo ha rechazado (HTTP { $status })
# A change, such as saving an album, may have reached Spotify or not.
change-uncertain = Comprueba en Spotify si ha funcionado
playback-rejected = Para reproducir se necesita Premium
playback-reauthorized = Spotify vuelve a permitirlo. Reintenta
# Retroamp cannot play music from Spotify by itself.
built-in-unavailable = Retroamp no puede reproducir Spotify
built-in-restarting = Reiniciando el reproductor…
built-in-stopped = El reproductor se detuvo de golpe
file-playback-unavailable = Ahora no se pueden reproducir archivos
# When Spotify's own app is to play.
no-spotify-device = Primero abre la app de Spotify
no-audio-device = En pausa: sin dispositivo de audio
audiobooks-unsupported = Aún no se pueden reproducir audiolibros
# { $name } is a track. The next one plays.
track-unavailable = No disponible: { $name }
nothing-playing = No suena nada
no-track-chosen = Elige una canción para reproducir
nothing-to-play = No hay nada que reproducir
# "Enabled" is what tracks are that are not skipped.
no-enabled-track = Todas estas canciones se omiten
file-not-in-library = Este archivo no está en la biblioteca
queue-changed = “{ now-playing }” ha cambiado. Reintenta
playlist-changed = La playlist ha cambiado. Reintenta
library-changed = La biblioteca ha cambiado. Reintenta
playlist-not-found = Esta playlist ya no existe
playback-replaced = Ahora suena otra cosa
playback-stopped = Se ha detenido la reproducción
spotify-was-disconnected = Spotify se ha desconectado
playback-not-started = La reproducción no ha empezado
# { $cause } is another of these texts. The volume is saved, but the player does not follow it yet.
volume-not-applied = Volumen guardado, pero no aplicado: { $cause }
repeat-not-applied = Repetir guardado, pero no aplicado: { $cause }
# What played before does not go on.
playback-not-resumed = No se puede seguir reproduciendo: { $cause }

## What Retune itself reports, about the library. As short as those about Spotify

change-not-saved = No se ha podido guardar el cambio
# Files may be damaged after restoring a backup went wrong. Nothing can be saved until then.
recovery-required = Reinicia Retroamp para reparar la biblioteca
# A sync or an import is changing it.
library-busy = La biblioteca está ocupada. Reintenta
track-not-in-library = Esta canción ya no está en la biblioteca
import-running = Ya se están añadiendo archivos
# { $file } is the name of the first one.
files-not-added = { $count ->
    [one] No se ha podido añadir { $file }
   *[other] { $count } archivos sin añadir, como { $file }
}
# Someone removes a track, but nothing was ever synced.
sync-before-removing = Primero sincroniza desde Spotify

## What Retune itself reports, about Last.fm, files and starting. As short as those about Spotify

lastfm-storage-failed = Last.fm apagado: reinicia Retroamp
lastfm-rejected = Last.fm rechaza esta versión de Retroamp
lastfm-unreachable = Last.fm tiene un problema. Prueba más tarde
lastfm-refused = Last.fm lo ha rechazado
lastfm-sign-in-expired = Last.fm esperó demasiado. Vuelve a conectar
lastfm-sign-in-replaced = Inicio de sesión en Last.fm cancelado
lastfm-sign-in-failed = No se ha podido conectar con Last.fm
importer-not-responding = Primero cierra la ventana de importación
importer-not-opened = La importación no se ha abierto
program-not-installed = No instalado junto a Retroamp: { $program }
program-not-started = No se ha podido iniciar { $program }
player-already-opening = Ya se está abriendo otro reproductor
folder-in-use = Otro Retune está usando { $folder }
data-not-loaded = No se pueden leer los datos de Retune
library-damaged = La biblioteca estaba dañada y ahora está vacía. La anterior está en { $file }
spotify-sign-in-damaged = Sesión de Spotify dañada. Vuelve a conectar
spotify-library-not-loaded = No se ha podido cargar la música de Spotify
backup-not-written = No se ha podido escribir la copia
backup-not-read = No se ha podido leer la copia
backup-invalid = No es una copia o está dañada
backup-unsupported = Copia de otra versión de Retune
cache-not-cleared = No se ha podido vaciar la caché de audio
list-comma = { ", " }
