### Spanish. What each text is for, and how long it can be, is in ../en/retroamp.ftl.

## Now and then, in several windows

connect-button = CONECTAR
disconnect-button = DESCONECTAR
loading = Cargando…
tracks = { $count ->
    [one] { $count } canción
   *[other] { $count } canciones
}
tracks-and-length = { tracks }, { $length }
hours-and-minutes = { $hours } h { $minutes } min
list-comma = { ", " }
playlist-not-shared = Spotify no comparte las canciones de esta playlist
today = Hoy
yesterday = Ayer

## The player: the small main window

suggest-connecting = Conecta Spotify para empezar
suggest-finding = Busca música con ML
suggest-playing = Inicia la reproducción
seek-to = Ir a { $time } / { $length }
volume-percent = Volumen: { $percent } %
volume-short = VOL { $percent }
playing-local = LOCAL
bitrate = { $rate } kbps
shuffle-switch = ALEATORIO
repeat-switch = REPETIR
repeat-one-switch = REP. 1
add-files-button = Añadir

## Messages that scroll through the display of the player for a few seconds

says-allow-playing = Spotify necesita otro OK para reproducir
says-adding = Añadiendo música…
says-added = { $count ->
    [one] { $count } canción añadida
   *[other] { $count } canciones añadidas
}
says-connect-spotify-first = Primero conecta Spotify
says-continue-in-browser = Continúa en tu navegador
says-spotify-connected = Spotify conectado
says-spotify-disconnected = Spotify desconectado
says-opening-importer = Abriendo la importación de Last.fm…
says-importer-open = La importación de Last.fm está abierta
says-syncing = Sincronizando con Spotify…
says-syncing-already = Spotify ya se está sincronizando
says-sync-waits = Spotify pide esperar. La sincronización seguirá más tarde
says-synced = Biblioteca de Spotify sincronizada
says-exported = Biblioteca exportada a { $file }
says-restored = { $count ->
    [one] Biblioteca restaurada: { $count } canción
   *[other] Biblioteca restaurada: { $count } canciones
}
says-merged = { $count ->
    [one] Copia de { $count } canción fusionada
   *[other] Copia de { $count } canciones fusionada
}
says-select-first = Primero selecciona una canción

## The playlist, below the player

now-playing = Reproduciendo ahora
all-music = Toda la música
choose-a-list = Elige una lista

## Last.fm, a strip below the player

lastfm-loading = Last.fm: cargando…
lastfm-allow = Last.fm: permite Retune en tu navegador
lastfm-signed-out = Last.fm: sesión cerrada, vuelve a conectar
lastfm-not-available = Last.fm: no disponible
lastfm-not-connected = Last.fm: no conectado
lastfm-scrobbling = Last.fm: scrobbles como { $name }
lastfm-connected = Last.fm: conectado como { $name }, sin scrobbles
scrobble-switch = SCROBBLE
says-lastfm-connected = Last.fm conectado
says-connect-lastfm-first = Primero conecta Last.fm

## The preferences

preferences-title = PREFERENCIAS
audio-heading = AUDIO
library-heading = BIBLIOTECA
quality-label = Calidad
play-with-label = Reproducir con
volume-label = Volumen
albums-label = Álbumes
counts-label = Contar como oída
cache-label = Caché de audio
sorting-label = Orden
account-label = Cuenta
language-label = Idioma
quality-normal = NORMAL
quality-high = ALTA
quality-very-high = MUY ALTA
play-with-spotify = APP DE SPOTIFY
same-volume = MISMO VOLUMEN PARA TODAS LAS CANCIONES
no-gaps = SIN PAUSAS ENTRE CANCIONES
percent-played = { $percent } %
at-the-end = AL FINAL
ignore-the = IGNORAR “THE” AL PRINCIPIO
add-all-of-spotify = AÑADIR TODA MI BIBLIOTECA DE SPOTIFY
connect-at-start = CONECTAR AL ABRIR RETROAMP
system-language = SISTEMA
cache-size = { $size } GB
cache-used = { $used } de { $limit } GB
less-than-a-bit = menos de 0,1
cache-empty = Vacía
cache-clearing = Vaciando…
clear-all = VACIAR TODO
clear-others = VACIAR OTRAS CALIDADES
account-connected = Conectado
account-not-connected = No conectado
account-needs-permissions = Faltan permisos
saved-right-away = Cada cambio se guarda al momento.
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
importer-menu = Importar de Last.fm…
add-files-menu = Añadir archivos o carpetas locales…
export-menu = Exportar biblioteca…
restore-menu = Restaurar biblioteca…
merge-menu = Fusionar biblioteca…
edit-menu = Edición
cut-menu = Cortar
copy-menu = Copiar
paste-menu = Pegar
select-all-menu = Seleccionar todo
view-menu = Visualización
player-menu = Reproductor
controls-menu = Controles
play-pause-menu = Reproducir/Pausa
previous-menu = Anterior
next-menu = Siguiente
account-menu = Cuenta
connect-menu = Conectar con Spotify…
disconnect-menu = Desconectar de Spotify
status-looking = Buscando la cuenta…
status-permissions = Conectado, faltan permisos nuevos
status-connected = Conectado
status-not-connected = No conectado
window-menu = Ventana
minimize-menu = Minimizar
close-menu = Cerrar
about-text = Retroamp, un pequeño reproductor para Retune
ok-button = OK

## Restoring or merging a library, in windows of the system

export-file-name = Biblioteca de Retune.json
restore-button = Restaurar
merge-button = Fusionar
replace-question = ¿Sustituir tu biblioteca?
replace-detail = { $count ->
    [one] La copia de seguridad ({ $count } canción, con sus playlists y ajustes) sustituirá a tu biblioteca. No se puede deshacer.
   *[other] La copia de seguridad ({ $count } canciones, con sus playlists y ajustes) sustituirá a tu biblioteca. No se puede deshacer.
}
replace-button = Sustituir
cancel-button = Cancelar

## Get Info: a window about one track

info-title = INFORMACIÓN
info-name = Nombre
info-artist = Artista
info-album = Álbum
info-track = N.º de pista
info-genre = Género
info-time = Duración
info-released = Lanzamiento
info-kind = Tipo
info-plays = Reproducciones
info-last-played = Última vez
info-added = Añadida
info-from = Origen
info-skipped = Omitida
info-file = Archivo
info-spotify-id = ID de Spotify
info-in-library = Biblioteca
info-rating = Valoración
info-album-rating = del álbum
info-other-genre = { $genre } (Spotify: { $original })
info-on-disc = { $track } del disco { $disc }
info-skipped-why = Solo suena si la eliges
info-not-in-library = No. Guárdala para ver más
info-never = Nunca
info-unknown-date = Desconocida
from-file = Archivo local
from-saved-track = Guardada en Spotify
from-saved-album = Álbum guardado “{ $album }”
from-retune = Conservada en Retune
from-unknown = Sincroniza desde Spotify para ver todo

## The library window: names of tabs, lists and columns

library-tab = BIBLIOTECA
my-music = MI MÚSICA
playlists = PLAYLISTS
view-added = Añadidas hace poco
view-played = Escuchadas hace poco
view-most = Más escuchadas
view-rated = Mejor valoradas
view-never = Nunca escuchadas
column-title = NOMBRE
column-artist = ARTISTA
column-album = ÁLBUM
column-genre = GÉNERO
column-year = AÑO
column-track = PISTA
column-disc = DISCO
column-time = TIEMPO
column-plays = VECES
column-rating = VALORACIÓN
column-last-played = ÚLTIMA VEZ
column-added = AÑADIDA
column-kind = TIPO
column-kbps = KBPS
column-artists = ARTISTAS
column-albums = ÁLBUMES
column-tracks = CANCIONES
column-release = LANZAMIENTOS
column-type = TIPO
all-genres = { $count ->
    [one] Todos ({ $count } género)
   *[other] Todos ({ $count } géneros)
}
all-artists = { $count ->
    [one] Todos ({ $count } artista)
   *[other] Todos ({ $count } artistas)
}
all-albums = { $count ->
    [one] Todos ({ $count } álbum)
   *[other] Todos ({ $count } álbumes)
}
no-genre = Sin género
unknown = Desconocido
unknown-artist = Sin artista
unknown-album = Sin álbum

## The library window: the buttons at the bottom, about the selected line

play-button = REPRODUCIR
add-button = + AÑADIR
columns-button = COLUMNAS
open-button = ABRIR
open-album-button = VER ÁLBUM
open-artist-button = VER ARTISTA
save-track-button = GUARDAR
remove-track-button = QUITAR
save-album-button = GUARDAR ÁLBUM
remove-album-button = QUITAR ÁLBUM
follow-switch = SEGUIR
following-switch = SIGUIENDO
more-button = MÁS

## The library window: the panel that chooses lists and columns

lists-heading = LISTAS
columns-heading = COLUMNAS
no-room = Las columnas doradas no caben. Haz clic para verlas.

## The library window: messages next to the buttons at the bottom

says-connect-to-play = Conecta Spotify para reproducir esto
says-added-to-queue = { $count ->
    [one] { $count } canción añadida a “{ now-playing }”
   *[other] { $count } canciones añadidas a “{ now-playing }”
}
says-track-saved = Canción guardada
says-track-removed = Canción quitada
says-album-saved = Álbum guardado
says-album-removed = Álbum quitado
says-following = Ahora sigues a { $name }
says-not-following = Ya no sigues a { $name }
says-connect-to-follow = Para seguir, elige “{ connect-again }” a la izquierda
says-type-first = Primero escribe qué buscar
says-paste-id-first = Primero pega el Client ID
says-address-copied = Copiado. Pégalo en el sitio de Spotify.
says-waiting-for-browser = Esperando a Spotify en tu navegador…
says-searching = Buscando…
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

search-button = BUSCAR
search-hint = Escribe un nombre arriba y haz clic en { search-button }.
searches = BÚSQUEDAS
following = SIGUIENDO
connect-again = Volver a conectar
back-button = ◂ VOLVER
releases = { $count ->
    [one] { $count } lanzamiento
   *[other] { $count } lanzamientos
}
releases-and-mine = { releases }, { $mine } en tu biblioteca
type-album = Álbum
type-single = Single
type-compilation = Recopilatorio
kind-of-file = Archivo de audio { $format }
saved-mark = MÍA

## The library window: connecting Spotify, in four steps

connect-heading = CONECTA SPOTIFY PARA EMPEZAR
connect-step-1 = 1. Crea tu propia app gratuita en el sitio de Spotify.
connect-step-1-details = { "   " }Elige “Web API”. Redirect URI: { $address }
open-site-button = ABRIR EL SITIO
copy-address-button = COPIAR LA URI
connect-step-2 = 2. Pega aquí su Client ID.
paste-button = PEGAR
connect-step-3 = 3. Permite Retune en el navegador y vuelve aquí.
connect-note = No conectado. Para reproducir se necesita Spotify Premium.
allow-heading = UN PASO MÁS
allow-why = Spotify vuelve a preguntar antes de que Retune pueda reproducir música.
allow-how = Permítelo en el navegador y vuelve aquí.
allow-button = PERMITIR REPRODUCIR
later-button = MÁS TARDE

## What Retune itself reports, about reading the library from Spotify

nothing-to-review = No hay nada que revisar.
review-expired = La lista de revisión ha cambiado mientras tanto. Vuelve a abrirla.
sync-failed = Retune no ha podido sincronizar Spotify; tu biblioteca no ha cambiado. Puede que la red esté bloqueando Spotify. Prueba con otra red o una VPN y vuelve a sincronizar.
syncing-tracks = Sincronizando canciones guardadas…
syncing-albums = Sincronizando álbumes guardados…
syncing-shows = Sincronizando podcasts guardados…
syncing-episodes = Sincronizando episodios guardados…
syncing-audiobooks = Sincronizando audiolibros guardados…
saving-library = Guardando la biblioteca…
synced-without-genres = Importado sin géneros (límite de solicitudes de Spotify): los géneros se completarán en una próxima sincronización.
sync-partial = Importación parcial. { $next }
sync-partial-progress = Importación parcial ({ $progress }). { $next }
partial-goes-on = Reanudación automática: { $time }.
partial-quota = Se ha agotado la cuota del Development Mode de Spotify. Vuelve a sincronizar cuando Spotify la restablezca.
partial-later = Para terminar, elige más tarde { file-menu } > { sync-menu }.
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
progress-pending = { $section ->
    [albums] álbumes pendientes
    [shows] podcasts pendientes
    [episodes] episodios pendientes
    [audiobooks] audiolibros pendientes
   *[tracks] canciones pendientes
}

## What Retune itself reports, about Spotify and playing

client-id-missing = Falta el Client ID de Spotify
connection-changed = La cuenta de Spotify cambió. Reintenta
sign-in-running = Ya se espera a Spotify en tu navegador
sign-in-port-taken = Otro programa usa el puerto { $port }
sign-in-timed-out = Nadie respondió en el navegador
sign-in-denied = Spotify no se ha permitido
sign-in-failed = No se ha podido conectar con Spotify
sign-in-expired = Sesión de Spotify cerrada. Vuelve a conectar
account-mismatch = Era otra cuenta de Spotify. Reintenta
permissions-missing = Vuelve a conectar Spotify: faltan permisos
browser-not-opened = El navegador no se ha abierto
sign-in-inaccessible = No se puede leer ni guardar la sesión
spotify-unreachable = No se puede contactar con Spotify
spotify-unavailable = Spotify tiene un problema. Prueba más tarde
spotify-limited = Spotify pide esperar
spotify-limited-until = Spotify pide esperar. Reanudación: { $time }
quota-used-up = Cuota de Spotify agotada
quota-used-up-until = Cuota de Spotify agotada. Reanudación: { $time }
spotify-refused = Spotify lo ha rechazado (HTTP { $status })
change-uncertain = Comprueba en Spotify si ha funcionado
playback-rejected = Para reproducir se necesita Premium
playback-reauthorized = Spotify vuelve a permitirlo. Reintenta
built-in-unavailable = Retroamp no puede reproducir Spotify
built-in-restarting = Reiniciando el reproductor…
built-in-stopped = El reproductor se detuvo de golpe
file-playback-unavailable = Ahora no se pueden reproducir archivos
no-spotify-device = Primero abre la app de Spotify
no-audio-device = En pausa: sin dispositivo de audio
audiobooks-unsupported = Aún no se pueden reproducir audiolibros
track-unavailable = No disponible: { $name }
nothing-playing = No suena nada
no-track-chosen = Elige una canción para reproducir
nothing-to-play = No hay nada que reproducir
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
volume-not-applied = Volumen guardado, pero no aplicado: { $cause }
repeat-not-applied = Repetir guardado, pero no aplicado: { $cause }
playback-not-resumed = No se puede seguir reproduciendo: { $cause }

## What Retune itself reports, about the library

change-not-saved = No se ha podido guardar el cambio
recovery-required = Reinicia Retroamp para reparar la biblioteca
library-busy = La biblioteca está ocupada. Reintenta
track-not-in-library = Esta canción ya no está en la biblioteca
import-running = Ya se están añadiendo archivos
files-not-added = { $count ->
    [one] No se ha podido añadir { $file }
   *[other] { $count } archivos sin añadir, como { $file }
}
sync-before-removing = Primero sincroniza desde Spotify

## What Retune itself reports, about Last.fm, files and starting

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

backup-retune = Guardar copia de Retune…
restore-retune = Restaurar Retune…
backup-saved = Copia verificada y guardada sin audio ni credenciales.
restore-detail = { $date } · { $count } pistas{ $account }. ¿Reemplazar todos los datos de Retune, incluidas las importaciones? Retroamp se cerrará. Vuelve a abrirlo para terminar. Se guardará una copia en la carpeta de datos.
backup-label = Copia de Retune

relink-folder = Volver a vincular carpeta de música…
relink-detail = Coincidencias { $matched }. Faltan { $missing }. Conflictos { $conflicts }. Solo se actualizarán los vínculos encontrados. No se moverán ni copiarán archivos.
relink-done = Pistas vinculadas { $count }.
relink-action = Vincular

relink-question = Faltan algunos archivos de música. ¿Localizar una carpeta ahora?
