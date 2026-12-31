# The menus, dialogs and window titles. PLATFORM() is "macos", "windows" or "linux".
# "&" stands before the letter that opens an item on Windows and Linux.

## Menu: the app itself

menu-preferences = Preferenze…
menu-hide = Nascondi Retune
menu-hide-others = Nascondi altre
menu-show-all = Mostra tutte
menu-quit =
    { PLATFORM() ->
        [macos] Esci da Retune
       *[other] &Esci
    }

## Menu: File

menu-file =
    { PLATFORM() ->
        [macos] Archivio
       *[other] File
    }
menu-setup-library = Configura libreria…
menu-get-info = Ottieni informazioni
# The window names this item too: messages.ts.
menu-sync = Sincronizza da Spotify
menu-lastfm-importer = Importa da Last.fm…
menu-add-files = Aggiungi file locali…
menu-add-folder = Aggiungi cartella locale…
menu-export = Esporta libreria…
menu-restore = Ripristina libreria…
menu-merge = Unisci libreria…

## Menu: Edit

menu-edit =
    { PLATFORM() ->
        [macos] Composizione
       *[other] Modifica
    }
menu-undo = Annulla
menu-redo = Ripeti
menu-cut = Ta&glia
menu-copy = &Copia
menu-paste = I&ncolla
menu-select-all =
    { PLATFORM() ->
        [macos] Seleziona tutto
       *[other] Seleziona &tutto
    }

## Menu: View

menu-view =
    { PLATFORM() ->
        [macos] Vista
       *[other] Visualizza
    }
menu-zoom-in = Ingrandisci
menu-zoom-out = Riduci
menu-actual-size = Dimensioni reali
menu-theme = Tema
menu-theme-system = Sistema
menu-theme-light = Chiaro
menu-theme-dark = Scuro
menu-browser = Mostra/nascondi browser colonne
menu-zebra = Righe alternate
menu-player = Player

## Menu: Controls

menu-controls = Controlli
menu-play-pause = Riproduci/Pausa
# The key that does the same.
key-space = Spazio
menu-previous = Brano precedente
menu-next = Brano successivo

## Menu: Account

menu-account = Account
menu-connect = Connetti a Spotify…
menu-disconnect = Disconnetti
account-connected = Connesso
account-permissions = Connesso, servono nuovi permessi
account-disconnected = Non connesso

## Menu: Window

menu-window = Finestra
menu-minimize =
    { PLATFORM() ->
        [macos] Contrai
       *[other] Ri&duci a icona
    }
menu-maximize =
    { PLATFORM() ->
        [macos] Zoom
       *[other] Ingr&andisci
    }
menu-close-window =
    { PLATFORM() ->
        [macos] Chiudi finestra
        [windows] Chiudi
       *[other] C&hiudi finestra
    }

## Menu: Help

menu-help = Aiuto
menu-about = Informazioni su Retune
about-text =
    Retune { $version }

    Le tue modifiche restano su questo computer

## Dialogs that choose files

files-audio = File audio
files-library = Libreria Retune
file-name-library = Libreria Retune

## Before a backup replaces the library

replace-question = Sostituire la tua libreria? L’operazione non si può annullare.
replace-yes = Sostituisci
replace-no = Annulla

## Window titles

title-preferences = Preferenze
title-importer = Importazione da Last.fm

## The importer window, when another player opened it

player-busy = Il player non risponde.
player-gone = Il player è stato chiuso.
player-permission = Prima consenti la riproduzione di Spotify nella finestra del player.

backup-retune = Esegui backup di Retune…
restore-retune = Ripristina Retune…
backup-saved = Backup verificato e salvato senza file audio né credenziali.
restore-detail = { $date } · { $count } brani{ $account }. Sostituire tutti i dati di Retune, comprese le importazioni? Retune si chiuderà. Riaprilo per terminare. Una copia verrà salvata nella cartella dei dati.
backup-label = Backup di Retune

relink-folder = Ricollega cartella musicale…
relink-detail = Trovati { $matched }. Mancanti { $missing }. Conflitti { $conflicts }. Cambiano solo i riferimenti trovati. Nessun file verrà spostato o copiato.
relink-done = Brani ricollegati { $count }.
relink-action = Ricollega

relink-question = Mancano alcuni file musicali. Scegliere una cartella ora?
