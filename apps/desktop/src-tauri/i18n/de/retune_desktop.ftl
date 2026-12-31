# English explains the names. What is missing here appears in English.

## Menu: the app itself

menu-preferences = Einstellungen …
menu-hide = Retune ausblenden
menu-hide-others = Andere ausblenden
menu-show-all = Alle einblenden
menu-quit =
    { PLATFORM() ->
        [macos] Retune beenden
       *[other] &Beenden
    }

## Menu: File

menu-file =
    { PLATFORM() ->
        [macos] Ablage
       *[other] Datei
    }
menu-setup-library = Mediathek einrichten …
menu-get-info = Informationen
menu-sync = Von Spotify synchronisieren
menu-lastfm-importer = Last.fm-Import …
menu-add-files = Lokale Dateien hinzufügen …
menu-add-folder = Lokalen Ordner hinzufügen …
menu-export = Mediathek exportieren …
menu-restore = Mediathek wiederherstellen …
menu-merge = Mediathek zusammenführen …

## Menu: Edit

menu-edit = Bearbeiten
menu-undo =
    { PLATFORM() ->
        [macos] Widerrufen
       *[other] Rückgängig
    }
menu-redo = Wiederholen
menu-cut = Aus&schneiden
menu-copy = &Kopieren
menu-paste = &Einfügen
menu-select-all =
    { PLATFORM() ->
        [macos] Alles auswählen
       *[other] Alles &markieren
    }

## Menu: View

menu-view =
    { PLATFORM() ->
        [macos] Darstellung
       *[other] Ansicht
    }
menu-zoom-in = Vergrößern
menu-zoom-out = Verkleinern
menu-actual-size = Originalgröße
menu-theme = Design
menu-theme-system = System
menu-theme-light = Hell
menu-theme-dark = Dunkel
menu-browser = Spaltenbrowser ein-/ausblenden
menu-zebra = Abwechselnde Zeilenfarben
menu-player = Player

## Menu: Controls

menu-controls = Steuerung
menu-play-pause = Wiedergabe/Pause
key-space = Leertaste
menu-previous = Vorheriger Titel
menu-next = Nächster Titel

## Menu: Account

menu-account = Konto
menu-connect = Mit Spotify verbinden …
menu-disconnect = Verbindung trennen
account-connected = Verbunden
account-permissions = Verbunden, neue Berechtigungen nötig
account-disconnected = Nicht verbunden

## Menu: Window

menu-window = Fenster
menu-minimize =
    { PLATFORM() ->
        [macos] Im Dock ablegen
       *[other] &Minimieren
    }
menu-maximize =
    { PLATFORM() ->
        [macos] Zoomen
       *[other] Ma&ximieren
    }
menu-close-window =
    { PLATFORM() ->
        [macos] Fenster schließen
        [windows] Schließen
       *[other] Fenster &schließen
    }

## Menu: Help

menu-help = Hilfe
menu-about = Über Retune
about-text =
    Retune { $version }

    Eigene Änderungen bleiben auf diesem Computer

## Dialogs that choose files

files-audio = Audiodateien
files-library = Retune-Mediathek
file-name-library = Retune-Mediathek

## Before a backup replaces the library

replace-question = Mediathek ersetzen? Das lässt sich nicht rückgängig machen.
replace-yes = Ersetzen
replace-no = Abbrechen

## Window titles

title-preferences = Einstellungen
title-importer = Last.fm-Import

## The importer window, when another player opened it

player-busy = Der Player reagiert nicht.
player-gone = Der Player wurde beendet.
player-permission = Erlaube zuerst die Spotify-Wiedergabe im Fenster des Players.

backup-retune = Retune sichern…
restore-retune = Retune wiederherstellen…
backup-saved = Sicherung geprüft und gespeichert. Audiodateien und Anmeldedaten sind ausgenommen.
restore-detail = { $date } · { $count } Titel{ $account }. Alle Retune-Daten einschließlich Importen ersetzen? Retune wird beendet. Zum Abschluss erneut öffnen. Eine Sicherung wird im App-Datenordner gespeichert.
backup-label = Retune-Sicherung

relink-folder = Musikordner neu verknüpfen…
relink-detail = Gefunden { $matched }. Fehlend { $missing }. Konflikte { $conflicts }. Nur passende Verweise ändern sich. Dateien werden weder verschoben noch kopiert.
relink-done = { $count } Titel neu verknüpft.
relink-action = Verknüpfen

relink-question = Einige Musikdateien fehlen. Jetzt einen Musikordner auswählen?
