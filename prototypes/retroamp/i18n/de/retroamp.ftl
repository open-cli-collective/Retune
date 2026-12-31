### German. What each text is for, and how long it can be, is in ../en/retroamp.ftl.

## Now and then, in several windows

connect-button = VERBINDEN
disconnect-button = TRENNEN
loading = Wird geladen …
tracks = { $count ->
    [one] { $count } Titel
   *[other] { $count } Titel
}
tracks-and-length = { tracks }, { $length }
hours-and-minutes = { $hours }:{ $minutes } h
list-comma = { ", " }
playlist-not-shared = Spotify gibt die Titel dieser Playlist nicht frei
today = Heute
yesterday = Gestern

## The player: the small main window

suggest-connecting = Spotify verbinden und loslegen
suggest-finding = Musik finden: ML drücken
suggest-playing = Wiedergabe starten
seek-to = Position: { $time } / { $length }
volume-percent = Lautstärke: { $percent } %
volume-short = VOL { $percent }
playing-local = LOKAL
bitrate = { $rate } kbit/s
shuffle-switch = ZUFALL
repeat-switch = SCHLEIFE
repeat-one-switch = 1 TITEL
add-files-button = Hinzufügen

## Messages that scroll through the display of the player for a few seconds

says-allow-playing = Spotify braucht noch ein OK zum Abspielen
says-adding = Musik wird hinzugefügt …
says-added = { $count ->
    [one] { $count } Titel hinzugefügt
   *[other] { $count } Titel hinzugefügt
}
says-connect-spotify-first = Zuerst Spotify verbinden
says-continue-in-browser = Weiter im Browser
says-spotify-connected = Spotify verbunden
says-spotify-disconnected = Spotify getrennt
says-opening-importer = Last.fm-Import wird geöffnet …
says-importer-open = Last.fm-Import ist geöffnet
says-syncing = Spotify wird synchronisiert …
says-syncing-already = Spotify wird bereits synchronisiert
says-sync-waits = Spotify bittet zu warten. Die Synchronisierung geht später weiter
says-synced = Spotify-Bibliothek synchronisiert
says-exported = Mediathek als { $file } exportiert
says-restored = { $count ->
    [one] Mediathek wiederhergestellt: { $count } Titel
   *[other] Mediathek wiederhergestellt: { $count } Titel
}
says-merged = { $count ->
    [one] Backup mit { $count } Titel zusammengeführt
   *[other] Backup mit { $count } Titeln zusammengeführt
}
says-select-first = Zuerst einen Titel auswählen

## The playlist, below the player

now-playing = Läuft gerade
all-music = Alle Titel
choose-a-list = Liste auswählen

## Last.fm, a strip below the player

lastfm-loading = Last.fm: wird geladen …
lastfm-allow = Last.fm: Retune im Browser erlauben
lastfm-signed-out = Last.fm: abgemeldet – erneut verbinden
lastfm-not-available = Last.fm: nicht verfügbar
lastfm-not-connected = Last.fm: nicht verbunden
lastfm-scrobbling = Last.fm: scrobbelt als { $name }
lastfm-connected = Last.fm: verbunden als { $name }, scrobbelt nicht
scrobble-switch = SCROBBELN
says-lastfm-connected = Last.fm verbunden
says-connect-lastfm-first = Zuerst Last.fm verbinden

## The preferences

preferences-title = EINSTELLUNGEN
audio-heading = AUDIO
library-heading = MEDIATHEK
quality-label = Qualität
play-with-label = Abspielen mit
volume-label = Lautstärke
albums-label = Alben
counts-label = Gilt als gespielt
cache-label = Audio-Cache
sorting-label = Sortierung
account-label = Konto
language-label = Sprache
quality-normal = NORMAL
quality-high = HOCH
quality-very-high = SEHR HOCH
play-with-spotify = SPOTIFY-APP
same-volume = FÜR ALLE TITEL ANGLEICHEN
no-gaps = LÜCKENLOS ABSPIELEN
percent-played = { $percent } %
at-the-end = AM ENDE
ignore-the = „THE“ AM ANFANG IGNORIEREN
add-all-of-spotify = GANZE SPOTIFY-BIBLIOTHEK AUTOMATISCH HINZUFÜGEN
connect-at-start = BEIM START VON RETROAMP VERBINDEN
system-language = SYSTEM
cache-size = { $size } GB
cache-used = { $used } von { $limit } GB
less-than-a-bit = unter 0,1
cache-empty = Leer
cache-clearing = Wird geleert …
clear-all = LEEREN
clear-others = ANDERE QUALITÄTEN LEEREN
account-connected = Verbunden
account-not-connected = Nicht verbunden
account-needs-permissions = Berechtigungen fehlen
saved-right-away = Jede Änderung wird sofort gespeichert.
spotify-app-plays = Die Spotify-App spielt ab: Qualität, Lücken und Cache entfallen.

## The menus at the top of the screen, as macOS words them

about-menu = Über Retroamp
preferences-menu = Einstellungen …
hide-menu = Retroamp ausblenden
hide-others-menu = Andere ausblenden
show-all-menu = Alle einblenden
quit-menu = Retroamp beenden
file-menu = Ablage
info-menu = Informationen
sync-menu = Von Spotify synchronisieren
importer-menu = Last.fm-Import …
add-files-menu = Lokale Dateien oder Ordner hinzufügen …
export-menu = Mediathek exportieren …
restore-menu = Mediathek wiederherstellen …
merge-menu = Mediathek zusammenführen …
edit-menu = Bearbeiten
cut-menu = Ausschneiden
copy-menu = Kopieren
paste-menu = Einfügen
select-all-menu = Alles auswählen
view-menu = Darstellung
player-menu = Player
controls-menu = Steuerung
play-pause-menu = Wiedergabe/Pause
previous-menu = Vorheriger Titel
next-menu = Nächster Titel
account-menu = Konto
connect-menu = Mit Spotify verbinden …
disconnect-menu = Verbindung zu Spotify trennen
status-looking = Konto wird gesucht …
status-permissions = Verbunden, neue Berechtigungen nötig
status-connected = Verbunden
status-not-connected = Nicht verbunden
window-menu = Fenster
minimize-menu = Im Dock ablegen
close-menu = Schließen
about-text = Retroamp, ein kleiner Player für Retune
ok-button = OK

## Restoring or merging a library, in windows of the system

export-file-name = Retune-Mediathek.json
restore-button = Wiederherstellen
merge-button = Zusammenführen
replace-question = Mediathek ersetzen?
replace-detail = { $count ->
    [one] Das Backup ersetzt die Mediathek durch seinen { $count } Titel, seine Playlists und Einstellungen. Das lässt sich nicht rückgängig machen.
   *[other] Das Backup ersetzt die Mediathek durch seine { $count } Titel, Playlists und Einstellungen. Das lässt sich nicht rückgängig machen.
}
replace-button = Ersetzen
cancel-button = Abbrechen

## Get Info: a window about one track

info-title = INFORMATIONEN
info-name = Name
info-artist = Interpret
info-album = Album
info-track = Titelnummer
info-genre = Genre
info-time = Dauer
info-released = Erschienen
info-kind = Art
info-plays = Wiedergaben
info-last-played = Zuletzt gehört
info-added = Hinzugefügt
info-from = Herkunft
info-skipped = Übersprungen
info-file = Datei
info-spotify-id = Spotify-ID
info-in-library = In Mediathek
info-rating = Bewertung
info-album-rating = vom Album
info-other-genre = { $genre } (bei Spotify: { $original })
info-on-disc = { $track } auf CD { $disc }
info-skipped-why = Nur bei direkter Auswahl
info-not-in-library = Nein – speichern, um mehr zu sehen
info-never = Nie
info-unknown-date = Unbekannt
from-file = Lokale Datei
from-saved-track = In Spotify gespeichert
from-saved-album = Gespeichertes Album „{ $album }“
from-retune = In Retune behalten
from-unknown = Für Details von Spotify synchronisieren

## The library window: names of tabs, lists and columns

library-tab = MEDIATHEK
my-music = MEINE MUSIK
playlists = PLAYLISTS
view-added = Zuletzt hinzugefügt
view-played = Zuletzt gespielt
view-most = Meistgespielt
view-rated = Am besten bewertet
view-never = Nie gespielt
column-title = TITEL
column-artist = INTERPRET
column-album = ALBUM
column-genre = GENRE
column-year = JAHR
column-track = NR.
column-disc = CD
column-time = ZEIT
column-plays = GEHÖRT
column-rating = BEWERTUNG
column-last-played = ZULETZT
column-added = HINZUGEFÜGT
column-kind = ART
column-kbps = KBIT/S
column-artists = INTERPRETEN
column-albums = ALBEN
column-tracks = TITEL
column-release = VERÖFFENTLICHUNGEN
column-type = TYP
all-genres = { $count ->
    [one] Alle ({ $count } Genre)
   *[other] Alle ({ $count } Genres)
}
all-artists = { $count ->
    [one] Alle ({ $count } Interpret)
   *[other] Alle ({ $count } Interpreten)
}
all-albums = { $count ->
    [one] Alle ({ $count } Album)
   *[other] Alle ({ $count } Alben)
}
no-genre = Ohne Genre
unknown = Unbekannt
unknown-artist = Ohne Interpret
unknown-album = Ohne Album

## The library window: the buttons at the bottom, about the selected line

play-button = SPIELEN
add-button = + DAZU
columns-button = SPALTEN
open-button = ÖFFNEN
open-album-button = ZUM ALBUM
open-artist-button = ZUM INTERPRETEN
save-track-button = SPEICHERN
remove-track-button = ENTFERNEN
save-album-button = ALBUM SPEICHERN
remove-album-button = ALBUM ENTFERNEN
follow-switch = FOLGEN
following-switch = FOLGE ICH
more-button = MEHR

## The library window: the panel that chooses lists and columns

lists-heading = LISTEN
columns-heading = SPALTEN
no-room = Goldene Spalten passen nicht. Zum Anzeigen klicken.

## The library window: messages next to the buttons at the bottom

says-connect-to-play = Zum Abspielen Spotify verbinden
says-added-to-queue = { $count ->
    [one] { $count } Titel zu „{ now-playing }“ hinzugefügt
   *[other] { $count } Titel zu „{ now-playing }“ hinzugefügt
}
says-track-saved = Titel gespeichert
says-track-removed = Titel entfernt
says-album-saved = Album gespeichert
says-album-removed = Album entfernt
says-following = Du folgst jetzt { $name }
says-not-following = Du folgst { $name } nicht mehr
says-connect-to-follow = Zum Folgen links „{ connect-again }“ wählen
says-type-first = Erst einen Suchbegriff eingeben
says-paste-id-first = Erst die Client ID einfügen
says-address-copied = Kopiert. Jetzt auf der Spotify-Website einfügen.
says-waiting-for-browser = Warten auf Spotify im Browser …
says-searching = Wird gesucht …
some-artists = { $shown } von { $count ->
    [one] { $count } Interpreten
   *[other] { $count } Interpreten
}
some-albums = { $shown } von { $count ->
    [one] { $count } Album
   *[other] { $count } Alben
}
some-tracks = { $shown } von { $count ->
    [one] { $count } Titel
   *[other] { $count } Titeln
}
some-releases = { $shown } von { $count }

## The library window: the Spotify tab

search-button = SUCHEN
search-hint = Oben einen Namen eingeben, dann auf { search-button } klicken.
searches = SUCHVERLAUF
following = GEFOLGT
connect-again = Erneut verbinden
back-button = ◂ ZURÜCK
releases = { $count ->
    [one] { $count } Veröffentlichung
   *[other] { $count } Veröffentlichungen
}
releases-and-mine = { releases }, { $mine } in deiner Mediathek
type-album = Album
type-single = Single
type-compilation = Compilation
kind-of-file = { $format }-Audiodatei
saved-mark = MEINS

## The library window: connecting Spotify, in four steps

connect-heading = SPOTIFY VERBINDEN UND LOSLEGEN
connect-step-1 = 1. Auf der Spotify-Website eine eigene, kostenlose App anlegen.
connect-step-1-details = { "   " }„Web API“ wählen. Redirect URI: { $address }
open-site-button = WEBSITE ÖFFNEN
copy-address-button = URI KOPIEREN
connect-step-2 = 2. Die Client ID hier einfügen.
paste-button = EINFÜGEN
connect-step-3 = 3. Retune im Browser erlauben, dann zurückkehren.
connect-note = Nicht verbunden. Zum Abspielen ist Spotify Premium nötig.
allow-heading = NOCH EIN SCHRITT
allow-why = Spotify fragt noch einmal, bevor Retune Musik abspielen darf.
allow-how = Im Browser erlauben, dann zurückkehren.
allow-button = WIEDERGABE ERLAUBEN
later-button = SPÄTER

## What Retune itself reports, about reading the library from Spotify

nothing-to-review = Es gibt nichts zu prüfen.
review-expired = Die Prüfliste hat sich inzwischen geändert. Öffne sie erneut.
sync-failed = Retune konnte Spotify nicht synchronisieren; die Mediathek bleibt unverändert. Möglicherweise blockiert das Netzwerk Spotify. Versuche es in einem anderen Netzwerk oder mit VPN und synchronisiere dann erneut.
syncing-tracks = Gespeicherte Titel werden synchronisiert …
syncing-albums = Gespeicherte Alben werden synchronisiert …
syncing-shows = Gespeicherte Podcasts werden synchronisiert …
syncing-episodes = Gespeicherte Folgen werden synchronisiert …
syncing-audiobooks = Gespeicherte Hörbücher werden synchronisiert …
saving-library = Mediathek wird gespeichert …
synced-without-genres = Ohne Genres importiert (Anfragelimit von Spotify) – die Genres werden bei einer späteren Synchronisierung ergänzt.
sync-partial = Teilweise importiert. { $next }
sync-partial-progress = Teilweise importiert ({ $progress }). { $next }
partial-goes-on = Der Rest folgt automatisch ab { $time }.
partial-quota = Das Development-Mode-Kontingent von Spotify ist aufgebraucht. Erneut synchronisieren, sobald Spotify es zurückgesetzt hat.
partial-later = Zum Abschließen später { file-menu } → { sync-menu } wählen.
progress-of = { $done } von { $total } { $section ->
    [albums] { $total ->
        [one] Album
       *[other] Alben
    }
    [shows] { $total ->
        [one] Podcast
       *[other] Podcasts
    }
    [episodes] { $total ->
        [one] Folge
       *[other] Folgen
    }
    [audiobooks] { $total ->
        [one] Hörbuch
       *[other] Hörbüchern
    }
   *[tracks] { $total ->
        [one] Titel
       *[other] Titeln
    }
}
progress-pending = { $section ->
    [albums] Alben
    [shows] Podcasts
    [episodes] Folgen
    [audiobooks] Hörbücher
   *[tracks] Titel
} ausstehend

## What Retune itself reports, about Spotify and playing

client-id-missing = Die Client ID für Spotify fehlt
connection-changed = Spotify-Konto geändert. Erneut versuchen
sign-in-running = Wartet schon auf Spotify im Browser
sign-in-port-taken = Ein anderes Programm nutzt Port { $port }
sign-in-timed-out = Keine Antwort im Browser
sign-in-denied = Zugriff auf Spotify abgelehnt
sign-in-failed = Verbindung mit Spotify fehlgeschlagen
sign-in-expired = Von Spotify abgemeldet. Erneut verbinden
account-mismatch = Anderes Spotify-Konto. Erneut versuchen
permissions-missing = Berechtigungen fehlen: Spotify neu verbinden
browser-not-opened = Der Browser hat sich nicht geöffnet
sign-in-inaccessible = Anmeldedaten für Spotify nicht zugänglich
spotify-unreachable = Spotify ist nicht erreichbar
spotify-unavailable = Störung bei Spotify. Später erneut versuchen
spotify-limited = Spotify bittet zu warten
spotify-limited-until = Spotify bittet, bis { $time } zu warten
quota-used-up = Spotify-Kontingent ist aufgebraucht
quota-used-up-until = Spotify-Kontingent bis { $time } aufgebraucht
spotify-refused = Spotify hat abgelehnt (HTTP { $status })
change-uncertain = In Spotify prüfen, ob es geklappt hat
playback-rejected = Zum Abspielen ist Spotify Premium nötig
playback-reauthorized = Wiedergabe wieder erlaubt. Erneut versuchen
built-in-unavailable = Retroamp kann Spotify gerade nicht abspielen
built-in-restarting = Player wird neu gestartet …
built-in-stopped = Der Player wurde unerwartet beendet
file-playback-unavailable = Dateien lassen sich gerade nicht abspielen
no-spotify-device = Zuerst die Spotify-App öffnen
no-audio-device = Angehalten: kein Audiogerät funktioniert
audiobooks-unsupported = Hörbücher lassen sich noch nicht abspielen
track-unavailable = Nicht verfügbar: { $name }
nothing-playing = Es läuft nichts
no-track-chosen = Titel zum Abspielen auswählen
nothing-to-play = Es gibt nichts abzuspielen
no-enabled-track = Alle diese Titel werden übersprungen
file-not-in-library = Diese Datei ist nicht in der Mediathek
queue-changed = „{ now-playing }“ geändert. Erneut versuchen
playlist-changed = Playlist geändert. Erneut versuchen
library-changed = Mediathek geändert. Erneut versuchen
playlist-not-found = Diese Playlist gibt es nicht mehr
playback-replaced = Inzwischen läuft etwas anderes
playback-stopped = Die Wiedergabe wurde gestoppt
spotify-was-disconnected = Verbindung zu Spotify wurde getrennt
playback-not-started = Die Wiedergabe startete nicht
volume-not-applied = Lautstärke gespeichert, nicht übernommen: { $cause }
repeat-not-applied = Schleife gespeichert, nicht übernommen: { $cause }
playback-not-resumed = Weiterspielen nicht möglich: { $cause }

## What Retune itself reports, about the library

change-not-saved = Die Änderung konnte nicht gespeichert werden
recovery-required = Mediathek reparieren: Retroamp neu starten
library-busy = Mediathek belegt. Gleich erneut versuchen
track-not-in-library = Dieser Titel ist nicht mehr in der Mediathek
import-running = Es werden bereits Dateien hinzugefügt
files-not-added = { $count ->
    [one] { $file } ließ sich nicht hinzufügen
   *[other] { $count } Dateien nicht hinzugefügt, z. B. { $file }
}
sync-before-removing = Vorher von Spotify synchronisieren

## What Retune itself reports, about Last.fm, files and starting

lastfm-storage-failed = Last.fm aus: Retroamp neu starten
lastfm-rejected = Last.fm lehnt diese Retroamp-Version ab
lastfm-unreachable = Störung bei Last.fm. Später erneut versuchen
lastfm-refused = Last.fm hat abgelehnt
lastfm-sign-in-expired = Last.fm hat zu lange gewartet. Neu verbinden
lastfm-sign-in-replaced = Last.fm-Anmeldung abgebrochen
lastfm-sign-in-failed = Verbindung mit Last.fm fehlgeschlagen
importer-not-responding = Erst das Import-Fenster schließen
importer-not-opened = Der Last.fm-Import hat sich nicht geöffnet
program-not-installed = Nicht neben Retroamp installiert: { $program }
program-not-started = { $program } ließ sich nicht starten
player-already-opening = Ein anderer Player öffnet sich bereits
folder-in-use = Ein anderes Retune nutzt { $folder }
data-not-loaded = Retunes Daten ließen sich nicht lesen
library-damaged = Die Mediathek war beschädigt und ist jetzt leer. Die alte liegt unter { $file }
spotify-sign-in-damaged = Spotify-Anmeldung beschädigt. Neu verbinden
spotify-library-not-loaded = Die Musik von Spotify ließ sich nicht laden
backup-not-written = Das Backup ließ sich nicht schreiben
backup-not-read = Das Backup ließ sich nicht lesen
backup-invalid = Kein Backup, oder die Datei ist beschädigt
backup-unsupported = Backup einer anderen Retune-Version
cache-not-cleared = Der Audio-Cache ließ sich nicht leeren

backup-retune = Retune sichern…
restore-retune = Retune wiederherstellen…
backup-saved = Sicherung geprüft und gespeichert. Audiodateien und Anmeldedaten sind ausgenommen.
restore-detail = { $date } · { $count } Titel{ $account }. Alle Retune-Daten einschließlich Importen ersetzen? Retroamp wird beendet. Zum Abschluss erneut öffnen. Eine Sicherung wird im App-Datenordner gespeichert.
backup-label = Retune-Sicherung

relink-folder = Musikordner neu verknüpfen…
relink-detail = Gefunden { $matched }. Fehlend { $missing }. Konflikte { $conflicts }. Nur passende Verweise ändern sich. Dateien werden weder verschoben noch kopiert.
relink-done = { $count } Titel neu verknüpft.
relink-action = Verknüpfen

relink-question = Einige Musikdateien fehlen. Jetzt einen Musikordner auswählen?
