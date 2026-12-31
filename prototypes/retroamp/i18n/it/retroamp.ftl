### Italian. What each text is for, and how long it can be, is in ../en/retroamp.ftl.

## Now and then, in several windows

connect-button = CONNETTI
disconnect-button = DISCONNETTI
loading = Caricamento…
tracks = { $count ->
    [one] { $count } brano
   *[other] { $count } brani
}
tracks-and-length = { tracks }, { $length }
hours-and-minutes = { $hours } h { $minutes } min
list-comma = { ", " }
playlist-not-shared = Spotify non condivide i brani di questa playlist
today = Oggi
yesterday = Ieri

## The player: the small main window

suggest-connecting = Connetti Spotify per iniziare
suggest-finding = Premi ML per trovare musica
suggest-playing = Premi play
seek-to = Vai a { $time } / { $length }
volume-percent = Volume: { $percent }%
volume-short = VOL { $percent }
playing-local = LOCALE
bitrate = { $rate } kbps
shuffle-switch = CASUALE
repeat-switch = RIPETI
repeat-one-switch = RIP. 1
add-files-button = Aggiungi

## Messages that scroll through the display of the player for a few seconds

says-allow-playing = Spotify chiede un altro OK per suonare
says-adding = Aggiunta della musica…
says-added = { $count ->
    [one] { $count } brano aggiunto
   *[other] { $count } brani aggiunti
}
says-connect-spotify-first = Prima connetti Spotify
says-continue-in-browser = Continua nel browser
says-spotify-connected = Spotify connesso
says-spotify-disconnected = Spotify disconnesso
says-opening-importer = Apertura dell’importazione da Last.fm…
says-importer-open = L’importazione da Last.fm è aperta
says-syncing = Sincronizzazione con Spotify…
says-syncing-already = Spotify si sta già sincronizzando
says-sync-waits = Spotify chiede di aspettare. La sincronizzazione riprenderà più tardi
says-synced = Libreria Spotify sincronizzata
says-exported = Libreria esportata in { $file }
says-restored = { $count ->
    [one] Libreria ripristinata: { $count } brano
   *[other] Libreria ripristinata: { $count } brani
}
says-merged = { $count ->
    [one] Unito un backup di { $count } brano
   *[other] Unito un backup di { $count } brani
}
says-select-first = Prima seleziona un brano

## The playlist, below the player

now-playing = In riproduzione
all-music = Tutta la musica
choose-a-list = Scegli un elenco

## Last.fm, a strip below the player

lastfm-loading = Last.fm: caricamento…
lastfm-allow = Last.fm: consenti Retune nel browser
lastfm-signed-out = Last.fm: disconnesso, connettiti di nuovo
lastfm-not-available = Last.fm: non disponibile
lastfm-not-connected = Last.fm: non connesso
lastfm-scrobbling = Last.fm: scrobbling come { $name }
lastfm-connected = Last.fm: connesso come { $name }, senza scrobbling
scrobble-switch = SCROBBLING
says-lastfm-connected = Last.fm connesso
says-connect-lastfm-first = Prima connetti Last.fm

## The preferences

preferences-title = PREFERENZE
audio-heading = AUDIO
library-heading = LIBRERIA
quality-label = Qualità
play-with-label = Riproduci con
volume-label = Volume
albums-label = Album
counts-label = Vale come ascolto
cache-label = Cache audio
sorting-label = Ordinamento
account-label = Account
language-label = Lingua
quality-normal = NORMALE
quality-high = ALTA
quality-very-high = MOLTO ALTA
play-with-spotify = APP SPOTIFY
same-volume = STESSO VOLUME PER TUTTI I BRANI
no-gaps = NESSUNA PAUSA TRA I BRANI
percent-played = { $percent }%
at-the-end = ALLA FINE
ignore-the = IGNORA “THE” INIZIALE
add-all-of-spotify = AGGIUNGI TUTTA LA MIA LIBRERIA SPOTIFY
connect-at-start = CONNETTI ALL’AVVIO DI RETROAMP
system-language = SISTEMA
cache-size = { $size } GB
cache-used = { $used } di { $limit } GB
less-than-a-bit = meno di 0,1
cache-empty = Vuota
cache-clearing = Svuotamento…
clear-all = SVUOTA TUTTO
clear-others = SVUOTA ALTRE QUALITÀ
account-connected = Connesso
account-not-connected = Non connesso
account-needs-permissions = Servono nuovi permessi
saved-right-away = Ogni modifica viene salvata subito.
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
importer-menu = Importa da Last.fm…
add-files-menu = Aggiungi file o cartelle locali…
export-menu = Esporta libreria…
restore-menu = Ripristina libreria…
merge-menu = Unisci libreria…
edit-menu = Composizione
cut-menu = Taglia
copy-menu = Copia
paste-menu = Incolla
select-all-menu = Seleziona tutto
view-menu = Vista
player-menu = Player
controls-menu = Controlli
play-pause-menu = Riproduci/Pausa
previous-menu = Precedente
next-menu = Successivo
account-menu = Account
connect-menu = Connetti a Spotify…
disconnect-menu = Disconnetti da Spotify
status-looking = Ricerca dell’account…
status-permissions = Connesso, servono nuovi permessi
status-connected = Connesso
status-not-connected = Non connesso
window-menu = Finestra
minimize-menu = Contrai
close-menu = Chiudi
about-text = Retroamp, un piccolo player per Retune
ok-button = OK

## Restoring or merging a library, in windows of the system

export-file-name = Libreria Retune.json
restore-button = Ripristina
merge-button = Unisci
replace-question = Sostituire la tua libreria?
replace-detail = { $count ->
    [one] Il backup ({ $count } brano, con le sue playlist e impostazioni) sostituirà la tua libreria. L’operazione non si può annullare.
   *[other] Il backup ({ $count } brani, con le sue playlist e impostazioni) sostituirà la tua libreria. L’operazione non si può annullare.
}
replace-button = Sostituisci
cancel-button = Annulla

## Get Info: a window about one track

info-title = INFORMAZIONI
info-name = Nome
info-artist = Artista
info-album = Album
info-track = N. traccia
info-genre = Genere
info-time = Durata
info-released = Uscita
info-kind = Tipo
info-plays = Riproduzioni
info-last-played = Ultimo ascolto
info-added = Aggiunto
info-from = Origine
info-skipped = Saltato
info-file = File
info-spotify-id = ID Spotify
info-in-library = In libreria
info-rating = Valutazione
info-album-rating = dell’album
info-other-genre = { $genre } (per Spotify: { $original })
info-on-disc = { $track } del disco { $disc }
info-skipped-why = Suona solo se lo scegli
info-not-in-library = No. Salvalo per vedere di più
info-never = Mai
info-unknown-date = Sconosciuta
from-file = File locale
from-saved-track = Salvato in Spotify
from-saved-album = Album salvato “{ $album }”
from-retune = Conservato in Retune
from-unknown = Sincronizza da Spotify per vedere tutto

## The library window: names of tabs, lists and columns

library-tab = LIBRERIA
my-music = LA MIA MUSICA
playlists = PLAYLIST
view-added = Aggiunti di recente
view-played = Ascoltati di recente
view-most = I più ascoltati
view-rated = Meglio valutati
view-never = Mai ascoltati
column-title = TITOLO
column-artist = ARTISTA
column-album = ALBUM
column-genre = GENERE
column-year = ANNO
column-track = TRACCIA
column-disc = DISCO
column-time = DURATA
column-plays = ASCOLTI
column-rating = VALUTAZIONE
column-last-played = ULTIMO ASCOLTO
column-added = AGGIUNTO
column-kind = TIPO
column-kbps = KBPS
column-artists = ARTISTI
column-albums = ALBUM
column-tracks = BRANI
column-release = USCITE
column-type = TIPO
all-genres = { $count ->
    [one] Tutti ({ $count } genere)
   *[other] Tutti ({ $count } generi)
}
all-artists = { $count ->
    [one] Tutti ({ $count } artista)
   *[other] Tutti ({ $count } artisti)
}
all-albums = { $count ->
    [one] Tutti ({ $count } album)
   *[other] Tutti ({ $count } album)
}
no-genre = Senza genere
unknown = Sconosciuto
unknown-artist = Senza artista
unknown-album = Senza album

## The library window: the buttons at the bottom, about the selected line

play-button = RIPRODUCI
add-button = + AGGIUNGI
columns-button = COLONNE
open-button = APRI
open-album-button = APRI ALBUM
open-artist-button = APRI ARTISTA
save-track-button = SALVA
remove-track-button = RIMUOVI
save-album-button = SALVA ALBUM
remove-album-button = RIMUOVI ALBUM
follow-switch = SEGUI
following-switch = SEGUI GIÀ
more-button = ALTRO

## The library window: the panel that chooses lists and columns

lists-heading = ELENCHI
columns-heading = COLONNE
no-room = Colonne dorate senza spazio. Fai clic per vederle.

## The library window: messages next to the buttons at the bottom

says-connect-to-play = Connetti Spotify per riprodurlo
says-added-to-queue = { $count ->
    [one] { $count } brano aggiunto a “{ now-playing }”
   *[other] { $count } brani aggiunti a “{ now-playing }”
}
says-track-saved = Brano salvato
says-track-removed = Brano rimosso
says-album-saved = Album salvato
says-album-removed = Album rimosso
says-following = Ora segui { $name }
says-not-following = Non segui più { $name }
says-connect-to-follow = Per seguire, scegli “{ connect-again }” a sinistra
says-type-first = Prima scrivi cosa cercare
says-paste-id-first = Prima incolla il Client ID
says-address-copied = Copiato. Incollalo sul sito di Spotify.
says-waiting-for-browser = In attesa di Spotify nel browser…
says-searching = Ricerca…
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

search-button = CERCA
search-hint = Scrivi un nome qui sopra, poi fai clic su { search-button }.
searches = RICERCHE
following = SEGUITI
connect-again = Riconnetti
back-button = ◂ INDIETRO
releases = { $count ->
    [one] { $count } uscita
   *[other] { $count } uscite
}
releases-and-mine = { releases }, { $mine } nella tua libreria
type-album = Album
type-single = Singolo
type-compilation = Compilation
kind-of-file = File audio { $format }
saved-mark = MIO

## The library window: connecting Spotify, in four steps

connect-heading = CONNETTI SPOTIFY PER INIZIARE
connect-step-1 = 1. Crea la tua app gratuita sul sito di Spotify.
connect-step-1-details = { "   " }Scegli “Web API”. Redirect URI: { $address }
open-site-button = APRI IL SITO
copy-address-button = COPIA L’URI
connect-step-2 = 2. Incolla qui il suo Client ID.
paste-button = INCOLLA
connect-step-3 = 3. Consenti Retune nel browser, poi torna qui.
connect-note = Non connesso. Per riprodurre serve Spotify Premium.
allow-heading = ANCORA UN PASSO
allow-why = Spotify chiede ancora una volta prima che Retune possa riprodurre musica.
allow-how = Consentilo nel browser, poi torna qui.
allow-button = CONSENTI RIPRODUZIONE
later-button = PIÙ TARDI

## What Retune itself reports, about reading the library from Spotify

nothing-to-review = Non c’è nulla da controllare.
review-expired = L’elenco da controllare è cambiato nel frattempo. Riaprilo.
sync-failed = Retune non è riuscito a sincronizzare Spotify; la tua libreria non è cambiata. Forse la rete blocca Spotify. Prova un’altra rete o una VPN, poi sincronizza di nuovo.
syncing-tracks = Sincronizzazione dei brani salvati…
syncing-albums = Sincronizzazione degli album salvati…
syncing-shows = Sincronizzazione dei podcast salvati…
syncing-episodes = Sincronizzazione degli episodi salvati…
syncing-audiobooks = Sincronizzazione degli audiolibri salvati…
saving-library = Salvataggio della libreria…
synced-without-genres = Importato senza generi (limite di richieste di Spotify): i generi verranno completati in una prossima sincronizzazione.
sync-partial = Importazione parziale. { $next }
sync-partial-progress = Importazione parziale ({ $progress }). { $next }
partial-goes-on = Ripresa automatica: { $time }.
partial-quota = La quota della Development Mode di Spotify è esaurita. Sincronizza di nuovo quando Spotify la azzera.
partial-later = Per completarla, scegli più tardi { file-menu } > { sync-menu }.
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
progress-pending = { $section ->
    [albums] album in attesa
    [shows] podcast in attesa
    [episodes] episodi in attesa
    [audiobooks] audiolibri in attesa
   *[tracks] brani in attesa
}

## What Retune itself reports, about Spotify and playing

client-id-missing = Manca il Client ID di Spotify
connection-changed = Account Spotify cambiato. Riprova
sign-in-running = Spotify ti aspetta già nel browser
sign-in-port-taken = Un altro programma usa la porta { $port }
sign-in-timed-out = Nessuna risposta nel browser
sign-in-denied = Spotify non è stato consentito
sign-in-failed = Connessione a Spotify non riuscita
sign-in-expired = Spotify disconnesso. Riconnettiti
account-mismatch = Era un altro account Spotify. Riprova
permissions-missing = Riconnetti Spotify: servono nuovi permessi
browser-not-opened = Il browser non si è aperto
sign-in-inaccessible = Dati di accesso Spotify non leggibili
spotify-unreachable = Spotify non è raggiungibile
spotify-unavailable = Spotify ha un problema. Riprova più tardi
spotify-limited = Spotify chiede di aspettare
spotify-limited-until = Spotify chiede di aspettare. Ripresa: { $time }
quota-used-up = Quota di Spotify esaurita
quota-used-up-until = Quota di Spotify esaurita. Ripresa: { $time }
spotify-refused = Spotify ha rifiutato (HTTP { $status })
change-uncertain = Controlla in Spotify se ha funzionato
playback-rejected = Per riprodurre serve Spotify Premium
playback-reauthorized = Spotify ora può suonare. Riprova
built-in-unavailable = Retroamp ora non può riprodurre Spotify
built-in-restarting = Riavvio del player…
built-in-stopped = Il player si è fermato all’improvviso
file-playback-unavailable = Ora non si possono riprodurre file
no-spotify-device = Prima apri l’app Spotify
no-audio-device = In pausa: nessun dispositivo audio
audiobooks-unsupported = Audiolibri non ancora riproducibili
track-unavailable = Non disponibile: { $name }
nothing-playing = Non suona niente
no-track-chosen = Scegli un brano da riprodurre
nothing-to-play = Non c’è nulla da riprodurre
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
volume-not-applied = Volume salvato, ma non applicato: { $cause }
repeat-not-applied = Ripeti salvato, ma non applicato: { $cause }
playback-not-resumed = Impossibile continuare: { $cause }

## What Retune itself reports, about the library

change-not-saved = Impossibile salvare la modifica
recovery-required = Riavvia Retroamp per riparare la libreria
library-busy = La libreria è occupata. Riprova tra poco
track-not-in-library = Questo brano non è più nella libreria
import-running = Si stanno già aggiungendo file
files-not-added = { $count ->
    [one] Impossibile aggiungere { $file }
   *[other] { $count } file non aggiunti, tra cui { $file }
}
sync-before-removing = Prima sincronizza da Spotify

## What Retune itself reports, about Last.fm, files and starting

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

backup-retune = Esegui backup di Retune…
restore-retune = Ripristina Retune…
backup-saved = Backup verificato e salvato senza file audio né credenziali.
restore-detail = { $date } · { $count } brani{ $account }. Sostituire tutti i dati di Retune, comprese le importazioni? Retroamp si chiuderà. Riaprilo per terminare. Una copia verrà salvata nella cartella dei dati.
backup-label = Backup di Retune

relink-folder = Ricollega cartella musicale…
relink-detail = Trovati { $matched }. Mancanti { $missing }. Conflitti { $conflicts }. Cambiano solo i riferimenti trovati. Nessun file verrà spostato o copiato.
relink-done = Brani ricollegati { $count }.
relink-action = Ricollega

relink-question = Mancano alcuni file musicali. Scegliere una cartella ora?
