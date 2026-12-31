# The menus, dialogs and window titles. PLATFORM() is "macos", "windows" or "linux".
# "&" stands before the letter that opens an item on Windows and Linux.

## Menu: the app itself

menu-preferences = Préférences…
menu-hide = Masquer Retune
menu-hide-others = Masquer les autres
menu-show-all = Tout afficher
menu-quit =
    { PLATFORM() ->
        [macos] Quitter Retune
       *[other] &Quitter
    }

## Menu: File

menu-file = Fichier
menu-setup-library = Configurer la bibliothèque…
menu-get-info = Lire les informations
# The window names this item too: messages.ts.
menu-sync = Synchroniser depuis Spotify
menu-lastfm-importer = Import Last.fm…
menu-add-files = Ajouter des fichiers locaux…
menu-add-folder = Ajouter un dossier local…
menu-export = Exporter la bibliothèque…
menu-restore = Restaurer la bibliothèque…
menu-merge = Fusionner une bibliothèque…

## Menu: Edit

menu-edit = Édition
menu-undo = Annuler
menu-redo = Rétablir
menu-cut = Coupe&r
menu-copy = &Copier
menu-paste = C&oller
menu-select-all =
    { PLATFORM() ->
        [macos] Tout sélectionner
       *[other] &Tout sélectionner
    }

## Menu: View

menu-view =
    { PLATFORM() ->
        [macos] Présentation
       *[other] Affichage
    }
menu-zoom-in = Zoom avant
menu-zoom-out = Zoom arrière
menu-actual-size = Taille réelle
menu-theme = Thème
menu-theme-system = Système
menu-theme-light = Clair
menu-theme-dark = Sombre
menu-browser = Afficher/masquer le navigateur de colonnes
menu-zebra = Lignes alternées
menu-player = Lecteur

## Menu: Controls

menu-controls = Commandes
menu-play-pause = Lecture/Pause
# The key that does the same.
key-space = Espace
menu-previous = Morceau précédent
menu-next = Morceau suivant

## Menu: Account

menu-account = Compte
menu-connect = Se connecter à Spotify…
menu-disconnect = Se déconnecter
account-connected = Connecté
account-permissions = Connecté, nouvelles autorisations requises
account-disconnected = Non connecté

## Menu: Window

menu-window = Fenêtre
menu-minimize =
    { PLATFORM() ->
        [macos] Placer dans le Dock
       *[other] &Réduire
    }
menu-maximize =
    { PLATFORM() ->
        [macos] Réduire/agrandir
       *[other] &Agrandir
    }
menu-close-window =
    { PLATFORM() ->
        [macos] Fermer la fenêtre
        [windows] Fermer
       *[other] &Fermer la fenêtre
    }

## Menu: Help

menu-help = Aide
menu-about = À propos de Retune
about-text =
    Retune { $version }

    Vos modifications restent sur cet ordinateur

## Dialogs that choose files

files-audio = Fichiers audio
files-library = Bibliothèque Retune
file-name-library = Bibliotheque Retune

## Before a backup replaces the library

replace-question = Remplacer votre bibliothèque ? Cette action est irréversible.
replace-yes = Remplacer
replace-no = Annuler

## Window titles

title-preferences = Préférences
title-importer = Import Last.fm

## The importer window, when another player opened it

player-busy = Le lecteur ne répond pas.
player-gone = Le lecteur a été fermé.
player-permission = Autorisez d’abord la lecture Spotify dans la fenêtre du lecteur.

backup-retune = Sauvegarder Retune…
restore-retune = Restaurer Retune…
backup-saved = Sauvegarde vérifiée et enregistrée, sans fichiers audio ni identifiants.
restore-detail = { $date } · { $count } titres{ $account }. Remplacer toutes les données de Retune, y compris les imports en cours ? Retune va quitter. Rouvrez-le pour terminer. Une copie sera conservée dans le dossier de données.
backup-label = Sauvegarde Retune

relink-folder = Relier le dossier de musique…
relink-detail = Correspondances { $matched }. Introuvables { $missing }. Conflits { $conflicts }. Seuls les liens trouvés changent. Aucun fichier déplacé ou copié.
relink-done = { $count } titres reliés.
relink-action = Relier

relink-question = Des fichiers audio sont introuvables. Choisir un dossier de musique maintenant ?
