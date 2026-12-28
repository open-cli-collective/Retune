### Everything that Retroamp says, in English. The other languages translate this.
###
### The comment above a text says where it is, for whoever translates it. "Max 9"
### is the number of letters that its place has room for, whatever the language,
### without those of the values in it. A test checks them. Without one the place grows, or the end is cut off with
### an ellipsis.

## Now and then, in several windows

# Button that starts to connect an account, or connects it again.
# Max 22
connect-button = CONNECTER
# Button that disconnects the account.
disconnect-button = DÉCONNECTER
# In place of a list or number that is still being read.
loading = Chargement…
# How many tracks a list has.
# Max 14
tracks = { $count ->
    [one] { $count } morceau
   *[other] { $count } morceaux
}
# At the end of a list: how many tracks, and how long they play, such as "7 tracks, 35:50".
tracks-and-length = { tracks }, { $length }
# How long a list plays when it is more than an hour, such as "2h 05m". Minutes always have two digits.
hours-and-minutes = { $hours } h { $minutes }
# A list or column of the user's own playlists cannot be opened, because Spotify keeps its tracks to itself.
playlist-not-shared = Spotify ne partage pas les morceaux de cette playlist
# In the column of when a track was played or added.
# Max 14
today = Aujourd’hui
# Max 14
yesterday = Hier

## The player: the small main window

# In the display of the empty player, which has no music at all and no Spotify account.
# Max 33
suggest-connecting = Connectez Spotify pour commencer
# In the display of the empty player: "ML" is what is written on the button that opens the library. Keep ML.
# Max 33
suggest-finding = Trouvez la musique avec ML
# In the display of the player while nothing plays.
# Max 33
suggest-playing = Appuyez sur lecture
# In the display while someone drags the position in the track, such as "Seek to 1:05 / 3:20".
seek-to = Position : { $time } / { $length }
# In the display while someone drags the volume.
volume-percent = Volume : { $percent } %
# Below the display, with the volume from 0 to 100.
# Max 8
volume-short = VOL { $percent }
# Below the display: what plays is a file on this computer. The same place says SPOTIFY for the others.
# Max 10
playing-local = LOCAL
# Below the display: how good the sound of the track is, in kilobits per second.
# Max 11
bitrate = { $rate } kbit/s
# Switch with a light that plays the tracks in random order.
# Max 9
shuffle-switch = ALÉATOIRE
# Switch with a light that plays all tracks again and again.
# Max 8
repeat-switch = RÉPÉTER
# The same switch, when it repeats only the one track. "REP" is short for REPEAT.
# Max 8
repeat-one-switch = RÉP. 1
# Button of the system's window that chooses files and folders to add to the library.
add-files-button = Ajouter

## Messages that scroll through the display of the player for a few seconds

# Spotify wants another permission before Retroamp may play. The library opens and shows how.
says-allow-playing = Spotify demande encore un OK pour lire
says-adding = Ajout de musique…
says-added = { $count ->
    [one] { $count } morceau ajouté
   *[other] { $count } morceaux ajoutés
}
# After someone wants something that needs a Spotify account.
says-connect-spotify-first = Connectez d’abord Spotify
# Spotify's page is open in the web browser, and the user goes on there.
says-continue-in-browser = Continuez dans votre navigateur
says-spotify-connected = Spotify connecté
says-spotify-disconnected = Spotify déconnecté
# The importer is a window of its own that takes over what was played from Last.fm.
says-opening-importer = Ouverture de l’import Last.fm…
says-importer-open = L’import Last.fm est ouvert
# Sync: reading the user's library from Spotify.
says-syncing = Synchronisation avec Spotify…
says-syncing-already = Synchronisation déjà en cours
# Spotify allows only so many questions in a time.
says-sync-waits = Spotify demande d’attendre. La synchronisation reprendra plus tard
says-synced = Bibliothèque Spotify synchronisée
# { $file } is the name of the file.
says-exported = Bibliothèque exportée vers { $file }
# All music and settings now are those of a backup.
says-restored = { $count ->
    [one] Bibliothèque restaurée : { $count } morceau
   *[other] Bibliothèque restaurée : { $count } morceaux
}
# The music of a backup was added to the library.
says-merged = { $count ->
    [one] Sauvegarde de { $count } morceau fusionnée
   *[other] Sauvegarde de { $count } morceaux fusionnée
}
# Someone asks for information while no track is selected.
says-select-first = Sélectionnez d’abord un morceau

## The playlist, below the player

# Name of the list of what is playing, on the button that chooses another list.
# Max 33
now-playing = En cours de lecture
# Name of the list of the whole library. It is also the first of the views in the library window.
# Max 22
all-music = Toute la musique
# Next to that button while the lists to choose from are shown.
# Max 30
choose-a-list = Choisissez une liste

## Last.fm, a strip below the player. Scrobbling is what Last.fm calls noting what someone plays

# The line about the account. All of them start with "Last.fm:".
# Max 64
lastfm-loading = Last.fm : chargement…
# The user has to agree on the page of Last.fm that is open in the browser.
# Max 64
lastfm-allow = Last.fm : autorisez Retune dans votre navigateur
# Max 64
lastfm-signed-out = Last.fm : déconnecté, reconnectez-vous
# This copy of the program cannot use Last.fm.
# Max 64
lastfm-not-available = Last.fm : indisponible
# Max 64
lastfm-not-connected = Last.fm : non connecté
# { $name } is the name of the account, with at most 15 letters.
# Max 49
lastfm-scrobbling = Last.fm : scrobble en tant que { $name }
# Max 49
lastfm-connected = Last.fm : connecté en tant que { $name }, sans scrobble
# Switch with a light: whether what plays is noted at Last.fm.
scrobble-switch = SCROBBLER
# Messages in the display of the player.
says-lastfm-connected = Last.fm connecté
says-connect-lastfm-first = Connectez d’abord Last.fm

## The preferences

# Name of the window, in its title bar.
# Max 40
preferences-title = PRÉFÉRENCES
# Headings of the two parts.
# Max 30
audio-heading = AUDIO
# Max 30
library-heading = BIBLIOTHÈQUE
# Names in front of the switches. Quality is that of the sound from Spotify.
# Max 17
quality-label = Qualité
# Which program plays the music of Spotify: Retroamp or Spotify's own app.
# Max 17
play-with-label = Lire avec
# Max 17
volume-label = Volume
# In front of the switch NO GAPS BETWEEN TRACKS.
# Max 17
albums-label = Albums
# In front of how much of a track has to be played to count: 50%, 75%, 90% or AT THE END.
# Max 17
counts-label = Compté comme lu
# In front of how large the store for music from Spotify may be, such as 5 GB.
# Max 17
cache-label = Cache audio
# Max 17
sorting-label = Tri
# Max 17
account-label = Compte
# In front of the menu that chooses the language.
# Max 17
language-label = Langue
# Switches for the quality. All three are in one line, with at most 45 letters together.
quality-normal = NORMALE
quality-high = HAUTE
quality-very-high = TRÈS HAUTE
# Switch: Spotify's own app plays the music. The other choice is RETROAMP.
play-with-spotify = APP SPOTIFY
# Switch: loud and quiet tracks play equally loud.
# Max 53
same-volume = MÊME VOLUME POUR TOUS LES MORCEAUX
# Switch: the next track starts without a pause.
# Max 53
no-gaps = SANS BLANC ENTRE LES MORCEAUX
# Switches: a track counts as played after that much of it.
# Max 4
percent-played = { $percent } %
# Switch: a track counts as played only when it has ended.
# Max 25
at-the-end = À LA FIN
# Switch: The Beatles are sorted under B. The English article is meant, so keep "THE".
# Max 53
ignore-the = IGNORER « THE » EN DÉBUT DE NOM
# Switch: everything that is saved in Spotify gets into the library by itself.
# Max 53
add-all-of-spotify = AJOUTER TOUTE MA BIBLIOTHÈQUE SPOTIFY
# Switch: connects to Spotify by itself.
# Max 53
connect-at-start = CONNECTER AU DÉMARRAGE DE RETROAMP
# First line in the menu of languages: that of the computer. The others are ENGLISH, DEUTSCH and so on.
# Max 20
system-language = SYSTÈME
# Switches for how large the store for music may be.
# Max 8
cache-size = { $size } Go
# How full the store for music is. It is in one line with both buttons after it, with at most 41 letters together, without the numbers.
cache-used = { $used }/{ $limit } Go
# For { $used }, when it is less than that. Write the number as the language does, such as 0,1.
less-than-a-bit = moins de 0,1
cache-empty = Vide
cache-clearing = Vidage…
# Buttons that delete the stored music: all of it, or what was stored in another quality than the one that is chosen now.
clear-all = TOUT VIDER
clear-others = VIDER LES AUTRES QUALITÉS
# The Spotify account, in front of the button CONNECT or DISCONNECT.
# Max 24
account-connected = Connecté
# Max 24
account-not-connected = Non connecté
# Max 24
account-needs-permissions = Autorisations requises
# The line at the bottom of the window.
# Max 76
saved-right-away = Chaque modification est enregistrée immédiatement.
# The line at the bottom, when Spotify's own app plays.
# Max 76
spotify-app-plays = L’app Spotify joue : qualité, blancs et cache ne s’appliquent pas.

## The menus at the top of the screen, as macOS words them

about-menu = À propos de Retroamp
preferences-menu = Préférences…
hide-menu = Masquer Retroamp
hide-others-menu = Masquer les autres
show-all-menu = Tout afficher
quit-menu = Quitter Retroamp
file-menu = Fichier
info-menu = Lire les informations
sync-menu = Synchroniser depuis Spotify
# Opens the window that takes over what was played from Last.fm.
importer-menu = Import Last.fm…
add-files-menu = Ajouter des fichiers ou dossiers locaux…
export-menu = Exporter la bibliothèque…
# Replaces the library with a backup.
restore-menu = Restaurer la bibliothèque…
# Adds a backup to the library.
merge-menu = Fusionner une bibliothèque…
edit-menu = Édition
cut-menu = Couper
copy-menu = Copier
paste-menu = Coller
select-all-menu = Tout sélectionner
view-menu = Présentation
# In View. In it are the names of the two programs, Retune and Retroamp, to switch between them.
player-menu = Lecteur
controls-menu = Commandes
play-pause-menu = Lecture/Pause
previous-menu = Précédent
next-menu = Suivant
account-menu = Compte
connect-menu = Se connecter à Spotify…
disconnect-menu = Se déconnecter de Spotify
# In the menu Account, only to read: how things are with the account.
status-looking = Recherche du compte…
status-permissions = Connecté, nouvelles autorisations requises
status-connected = Connecté
status-not-connected = Non connecté
window-menu = Fenêtre
minimize-menu = Placer dans le Dock
close-menu = Fermer
# The text of About Retroamp where the system has no window for that.
about-text = Retroamp, un petit lecteur pour Retune
ok-button = OK

## Restoring or merging a library, in windows of the system

# Name that is suggested for the file of an export. Keep ".json".
export-file-name = Bibliotheque Retune.json
# Buttons of the window that chooses the file of a backup.
restore-button = Restaurer
merge-button = Fusionner
# The question before everything is replaced, and what is below it.
replace-question = Remplacer votre bibliothèque ?
replace-detail = { $count ->
    [one] La sauvegarde ({ $count } morceau, avec ses playlists et ses réglages) remplacera votre bibliothèque. Cette action est irréversible.
   *[other] La sauvegarde ({ $count } morceaux, avec ses playlists et ses réglages) remplacera votre bibliothèque. Cette action est irréversible.
}
# Answers to the question.
replace-button = Remplacer
cancel-button = Annuler

## Get Info: a window about one track

# Name of the window, in its title bar.
# Max 40
info-title = INFORMATIONS
# Names in front of what is known about the track.
# Max 14
info-name = Nom
# Max 14
info-artist = Artiste
# Max 14
info-album = Album
# The number of the track on the album.
# Max 14
info-track = N° de piste
# Max 14
info-genre = Genre
# How long it plays.
# Max 14
info-time = Durée
# When the album came out.
# Max 14
info-released = Date de sortie
# The kind of file, such as MP3.
# Max 14
info-kind = Type
# How often it was played.
# Max 14
info-plays = Lectures
# Max 14
info-last-played = Dernière fois
# When it was added to the library.
# Max 14
info-added = Date d’ajout
# Why it is in the library, such as "Local file" or "Saved in Spotify".
# Max 14
info-from = Origine
# In front of "Plays only when you choose it".
# Max 14
info-skipped = Ignoré
# Where the file is.
# Max 14
info-file = Fichier
# Max 14
info-spotify-id = ID Spotify
# In front of "No. Save it to see more".
# Max 14
info-in-library = Bibliothèque
# Below the others, in front of five stars.
# Max 13
info-rating = Note
# After the stars, when the rating is that of the whole album.
# Max 24
info-album-rating = de l’album
# What stands after those names. The library has the genre { $genre }, and Spotify another one.
info-other-genre = { $genre } (Spotify : { $original })
# The number of a track on an album with more than one disc.
# Max 49
info-on-disc = { $track } sur le disque { $disc }
# Max 49
info-skipped-why = Lu seulement si vous le choisissez
# Max 49
info-not-in-library = Non. Enregistrez-le pour en voir plus
# It was not played yet.
# Max 49
info-never = Jamais
# Nobody knows when it was added.
# Max 49
info-unknown-date = Inconnue
# After "From". More than one of these can follow each other, with a comma between them.
from-file = Fichier local
from-saved-track = Enregistré dans Spotify
from-saved-album = Album enregistré « { $album } »
# It is no longer saved in Spotify, but stays in Retune.
from-retune = Conservé dans Retune
from-unknown = Synchronisez depuis Spotify pour tout voir

## The library window: names of tabs, lists and columns

# Tab with the user's own music. The other tab is SPOTIFY.
# Max 11
library-tab = BIBLIO
# Headings in the list on the left. Below them are the views and playlists.
# Max 20
my-music = MA MUSIQUE
# Max 20
playlists = PLAYLISTS
# Views below MY MUSIC.
# Max 22
view-added = Ajouts récents
# Max 22
view-played = Écoutés récemment
# Max 22
view-most = Les plus écoutés
# Max 22
view-rated = Mieux notés
# Max 22
view-never = Jamais écoutés
# Names of columns.
# Max 14
column-title = TITRE
# Max 14
column-artist = ARTISTE
# Max 14
column-album = ALBUM
# Max 14
column-genre = GENRE
# Max 6
column-year = ANNÉE
# The number of the track on its album.
# Max 7
column-track = N°
# The number of the disc.
# Max 6
column-disc = DISQUE
# How long the track plays.
# Max 6
column-time = DURÉE
# How often it was played.
# Max 7
column-plays = ÉCOUTES
# Five stars.
# Max 11
column-rating = NOTE
# Max 14
column-last-played = ÉCOUTÉ LE
# When it was added to the library.
# Max 14
column-added = AJOUTÉ LE
# The kind of file, such as MP3.
# Max 14
column-kind = TYPE
# Kilobits per second.
# Max 7
column-kbps = KBIT/S
# Name of the list of artists.
# Max 20
column-artists = ARTISTES
# Max 20
column-albums = ALBUMS
# Name of the list of tracks, and of the column with how many tracks an artist or album has.
# Max 10
column-tracks = MORCEAUX
# Name of the list of albums, singles and compilations of an artist.
# Max 20
column-release = PARUTIONS
# Whether it is an album, a single or a compilation.
# Max 13
column-type = TYPE
# The first line of the lists of genres, artists and albums, which chooses all of them.
# Max 20
all-genres = { $count ->
    [one] Tous ({ $count } genre)
   *[other] Tous ({ $count } genres)
}
# Max 20
all-artists = { $count ->
    [one] Tous ({ $count } artiste)
   *[other] Tous ({ $count } artistes)
}
# Max 20
all-albums = { $count ->
    [one] Tous ({ $count } album)
   *[other] Tous ({ $count } albums)
}
# In the list of genres: the tracks that have none.
# Max 22
no-genre = Sans genre
# In the lists: the name of an artist or album is not known.
# Max 17
unknown = Inconnu
# Max 17
unknown-artist = Artiste inconnu
# Max 17
unknown-album = Album inconnu

## The library window: the buttons at the bottom, about the selected line. All that are there at one time are in one line, so shorter is better

play-button = LIRE
# Puts it after what is already playing. Keep the plus.
add-button = + AJOUTER
# Opens the panel that chooses lists and columns.
columns-button = COLONNES
# Opens the selected album.
open-button = OUVRIR
open-album-button = VOIR L’ALBUM
open-artist-button = VOIR L’ARTISTE
# Saves it in the user's library at Spotify, or takes it out again. PLAY, + ADD, SAVE TRACK, OPEN ALBUM and MORE can be there together, with at most 40 letters.
save-track-button = ENREGISTRER
remove-track-button = RETIRER
save-album-button = ENREGISTRER ALBUM
remove-album-button = RETIRER L’ALBUM
# Switch with a light: whether the user follows this artist on Spotify.
follow-switch = SUIVRE
following-switch = ABONNÉ
# Reads more of a long list.
more-button = PLUS

## The library window: the panel that chooses lists and columns

# Headings in the panel.
# Max 13
lists-heading = LISTES
# Max 24
columns-heading = COLONNES
# Below the names of columns, of which some have a gold light, because the window is not wide enough for them.
# Max 53
no-room = Colonnes dorées masquées. Cliquez pour les voir.

## The library window: messages next to the buttons at the bottom

# Someone wants to play something that is on Spotify.
says-connect-to-play = Connectez Spotify pour lire ceci
says-added-to-queue = { $count ->
    [one] { $count } morceau ajouté à « { now-playing } »
   *[other] { $count } morceaux ajoutés à « { now-playing } »
}
says-track-saved = Morceau enregistré
says-track-removed = Morceau retiré
says-album-saved = Album enregistré
says-album-removed = Album retiré
# { $name } is an artist on Spotify.
says-following = Vous suivez { $name }
says-not-following = Vous ne suivez plus { $name }
# The list on the left has a line "Connect again" for this.
says-connect-to-follow = Pour suivre, choisissez « { connect-again } » à gauche
says-type-first = Saisissez d’abord une recherche
says-paste-id-first = Collez d’abord le Client ID
# The address is on the clipboard.
says-address-copied = Copié. Collez-le sur le site de Spotify.
says-waiting-for-browser = En attente de Spotify dans le navigateur…
says-searching = Recherche…
# How many of all there are the list has so far, such as "20 of 214 tracks".
some-artists = { $shown } sur { $count ->
    [one] { $count } artiste
   *[other] { $count } artistes
}
some-albums = { $shown } sur { $count ->
    [one] { $count } album
   *[other] { $count } albums
}
some-tracks = { $shown } sur { $count ->
    [one] { $count } morceau
   *[other] { $count } morceaux
}
some-releases = { $shown } sur { $count }

## The library window: the Spotify tab

# Button next to the field to search in.
# Max 14
search-button = RECHERCHER
# In the empty list, before the first search. SEARCH is that button.
# Max 74
search-hint = Saisissez un nom ci-dessus, puis cliquez sur { search-button }.
# Headings in the list on the left. Below the first is what the user searched for, and below the second the artists that they follow.
# Max 20
searches = RECHERCHES RÉCENTES
# Max 20
following = ABONNEMENTS
# A line below FOLLOWING that connects the account again, because Spotify wants another permission.
# Max 22
connect-again = Se reconnecter
# Goes back to the last page. Keep the arrow.
# Max 10
back-button = ◂ RETOUR
# On the page of an artist: how many albums, singles and compilations there are, and how many of them the user has.
# Max 50
releases = { $count ->
    [one] { $count } parution
   *[other] { $count } parutions
}
# Max 50
releases-and-mine = { releases }, { $mine } dans votre bibliothèque
# In a list of releases: what kind it is.
# Max 13
type-album = Album
# Max 13
type-single = Single
# Max 13
type-compilation = Compilation
# The kind of a file, such as "MPEG audio file" or "Apple Lossless audio file".
kind-of-file = Fichier audio { $format }
# In a narrow column: the track is in the user's library.
# Max 8
saved-mark = À MOI

## The library window: connecting Spotify, in four steps

# Heading.
# Max 60
connect-heading = CONNECTEZ SPOTIFY POUR COMMENCER
# "App" is an entry that every user makes on Spotify's site for developers. It costs nothing.
# Max 83
connect-step-1 = 1. Créez votre propre app gratuite sur le site de Spotify.
# "Web API" and "Redirect URI" are what Spotify's site calls them, in English only. An address with 30 letters follows. Keep the spaces, which put it below the text of step 1.
# Max 53
connect-step-1-details = { "   " }Choisissez « Web API ». Redirect URI : { $address }
# Opens Spotify's site in the browser.
# Max 22
open-site-button = OUVRIR LE SITE
# Copies that address.
# Max 22
copy-address-button = COPIER L’URI
# "Client ID" is what Spotify's site calls it.
# Max 83
connect-step-2 = 2. Collez ici son Client ID.
# Max 11
paste-button = COLLER
# Max 83
connect-step-3 = 3. Autorisez Retune dans le navigateur, puis revenez.
# The line at the bottom. Spotify Premium is what one pays for.
# Max 100
connect-note = Non connecté. La lecture nécessite Spotify Premium.
# Heading, after the account is connected: one permission is still missing.
# Max 60
allow-heading = ENCORE UNE ÉTAPE
# Max 98
allow-why = Spotify demande encore une fois avant que Retune puisse lire de la musique.
# Max 98
allow-how = Autorisez-le dans le navigateur, puis revenez.
# Opens that page of Spotify.
# Max 22
allow-button = AUTORISER LA LECTURE
# Goes on without it for now.
# Max 22
later-button = PLUS TARD

## What Retune itself reports, about reading the library from Spotify. Max does not apply: these scroll through the display of the player

nothing-to-review = Il n’y a rien à vérifier.
review-expired = La liste à vérifier a changé entre-temps. Rouvrez-la.
sync-failed = Retune n’a pas pu synchroniser Spotify ; votre bibliothèque n’a pas changé. Le réseau bloque peut-être Spotify. Essayez un autre réseau ou un VPN, puis synchronisez à nouveau.
# What is read right now.
syncing-tracks = Synchronisation des morceaux enregistrés…
syncing-albums = Synchronisation des albums enregistrés…
syncing-shows = Synchronisation des podcasts enregistrés…
syncing-episodes = Synchronisation des épisodes enregistrés…
syncing-audiobooks = Synchronisation des livres audio enregistrés…
saving-library = Enregistrement de la bibliothèque…
synced-without-genres = Importé sans genres (limite de requêtes Spotify) – les genres seront complétés lors d’une prochaine synchronisation.
# Only a part of the library could be read. { $next } is one of the three sentences below.
sync-partial = Import partiel. { $next }
# The same, with how far each part got, such as "2 of 5 albums, podcasts pending".
sync-partial-progress = Import partiel ({ $progress }). { $next }
# { $time } is a time, such as "14:30" or "29 Dec 2026, 14:30".
partial-goes-on = Reprise automatique : { $time }.
# "Development Mode" is what Spotify calls the limits for apps of one's own.
partial-quota = Le quota du Development Mode de Spotify est épuisé. Synchronisez à nouveau quand Spotify l’aura réinitialisé.
# { sync-menu } is the item in the menu File.
partial-later = Pour terminer, choisissez plus tard { file-menu } > { sync-menu }.
# One part in { $progress }: how many were read of how many.
progress-of = { $done } sur { $total } { $section ->
    [albums] { $total ->
        [one] album
       *[other] albums
    }
    [shows] { $total ->
        [one] podcast
       *[other] podcasts
    }
    [episodes] { $total ->
        [one] épisode
       *[other] épisodes
    }
    [audiobooks] { $total ->
        [one] livre audio
       *[other] livres audio
    }
   *[tracks] { $total ->
        [one] morceau
       *[other] morceaux
    }
}
# One part in { $progress }: it has not begun.
progress-pending = { $section ->
    [albums] albums en attente
    [shows] podcasts en attente
    [episodes] épisodes en attente
    [audiobooks] livres audio en attente
   *[tracks] morceaux en attente
}

## What Retune itself reports, about Spotify and playing. The display of the player scrolls, but the library window cuts off what is longer than about 45 letters, so shorter is better

client-id-missing = Le Client ID Spotify manque
connection-changed = Compte Spotify changé. Réessayez
sign-in-running = Spotify attend déjà dans le navigateur
# { $port } is a number that programs talk through.
sign-in-port-taken = Le port { $port } est utilisé par un autre programme
sign-in-timed-out = Pas de réponse dans le navigateur
# The user or Spotify said no in the browser.
sign-in-denied = Accès à Spotify refusé
sign-in-failed = Échec de la connexion à Spotify
sign-in-expired = Spotify déconnecté. Reconnectez-vous
# Playing was allowed for another account than the connected one.
account-mismatch = Autre compte Spotify. Réessayez
permissions-missing = Reconnectez Spotify : autorisations requises
browser-not-opened = Le navigateur ne s’est pas ouvert
# The sign-in is kept in the safe place of the system for passwords.
sign-in-inaccessible = Identifiants Spotify inaccessibles
spotify-unreachable = Spotify est injoignable
spotify-unavailable = Problème chez Spotify. Réessayez plus tard
# Spotify allows only so many questions in a time.
spotify-limited = Spotify demande d’attendre
spotify-limited-until = Spotify demande d’attendre. Reprise : { $time }
quota-used-up = Quota Spotify épuisé
quota-used-up-until = Quota Spotify épuisé. Reprise : { $time }
# { $status } is a number such as 403.
spotify-refused = Spotify a refusé (HTTP { $status })
# A change, such as saving an album, may have reached Spotify or not.
change-uncertain = Vérifiez dans Spotify si cela a marché
playback-rejected = La lecture nécessite Spotify Premium
playback-reauthorized = Lecture à nouveau autorisée. Réessayez
# Retroamp cannot play music from Spotify by itself.
built-in-unavailable = Retroamp ne peut pas lire Spotify
built-in-restarting = Redémarrage du lecteur…
built-in-stopped = Le lecteur s’est arrêté de façon inattendue
file-playback-unavailable = Fichiers illisibles pour l’instant
# When Spotify's own app is to play.
no-spotify-device = Ouvrez d’abord l’app Spotify
no-audio-device = En pause : aucun périphérique audio
audiobooks-unsupported = Livres audio pas encore pris en charge
# { $name } is a track. The next one plays.
track-unavailable = Indisponible : { $name }
nothing-playing = Aucune lecture en cours
no-track-chosen = Choisissez un morceau à lire
nothing-to-play = Rien à lire
# "Enabled" is what tracks are that are not skipped.
no-enabled-track = Tous ces morceaux sont ignorés
file-not-in-library = Ce fichier n’est pas dans la bibliothèque
queue-changed = « { now-playing } » a changé. Réessayez
playlist-changed = La playlist a changé. Réessayez
library-changed = La bibliothèque a changé. Réessayez
playlist-not-found = Cette playlist n’existe plus
playback-replaced = Autre chose est en cours de lecture
playback-stopped = La lecture a été arrêtée
spotify-was-disconnected = Spotify a été déconnecté
playback-not-started = La lecture n’a pas démarré
# { $cause } is another of these texts. The volume is saved, but the player does not follow it yet.
volume-not-applied = Volume enregistré, mais pas appliqué : { $cause }
repeat-not-applied = Répétition enregistrée, non appliquée : { $cause }
# What played before does not go on.
playback-not-resumed = Impossible de reprendre la lecture : { $cause }

## What Retune itself reports, about the library. As short as those about Spotify

change-not-saved = La modification n’a pas pu être enregistrée
# Files may be damaged after restoring a backup went wrong. Nothing can be saved until then.
recovery-required = Bibliothèque à réparer : redémarrez Retroamp
# A sync or an import is changing it.
library-busy = Bibliothèque occupée. Réessayez bientôt
track-not-in-library = Ce morceau n’est plus dans la bibliothèque
import-running = Ajout de fichiers déjà en cours
# { $file } is the name of the first one.
files-not-added = { $count ->
    [one] Impossible d’ajouter { $file }
   *[other] { $count } fichiers non ajoutés, dont { $file }
}
# Someone removes a track, but nothing was ever synced.
sync-before-removing = Synchronisez d’abord depuis Spotify

## What Retune itself reports, about Last.fm, files and starting. As short as those about Spotify

lastfm-storage-failed = Last.fm coupé : redémarrez Retroamp
lastfm-rejected = Last.fm refuse cette version de Retroamp
lastfm-unreachable = Problème chez Last.fm. Réessayez plus tard
lastfm-refused = Last.fm a refusé
lastfm-sign-in-expired = Last.fm a trop attendu. Reconnectez-vous
lastfm-sign-in-replaced = Connexion à Last.fm annulée
lastfm-sign-in-failed = Échec de la connexion à Last.fm
importer-not-responding = Fermez d’abord la fenêtre de l’import
importer-not-opened = L’import Last.fm ne s’est pas ouvert
program-not-installed = Pas installé à côté de Retroamp : { $program }
program-not-started = Impossible de lancer { $program }
player-already-opening = Un autre lecteur s’ouvre déjà
folder-in-use = Un autre Retune utilise { $folder }
data-not-loaded = Données de Retune illisibles
library-damaged = La bibliothèque était endommagée et est vide. L’ancienne est dans { $file }
spotify-sign-in-damaged = Session Spotify endommagée. Reconnectez-vous
spotify-library-not-loaded = Impossible de charger la musique Spotify
backup-not-written = La sauvegarde n’a pas pu être écrite
backup-not-read = La sauvegarde n’a pas pu être lue
backup-invalid = Pas une sauvegarde, ou fichier endommagé
backup-unsupported = Sauvegarde d’une autre version de Retune
cache-not-cleared = Le cache audio n’a pas pu être vidé
list-comma = { ", " }
