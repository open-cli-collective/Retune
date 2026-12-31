### French. What each text is for, and how long it can be, is in ../en/retroamp.ftl.

## Now and then, in several windows

connect-button = CONNECTER
disconnect-button = DÉCONNECTER
loading = Chargement…
tracks = { $count ->
    [one] { $count } morceau
   *[other] { $count } morceaux
}
tracks-and-length = { tracks }, { $length }
hours-and-minutes = { $hours } h { $minutes }
list-comma = { ", " }
playlist-not-shared = Spotify ne partage pas les morceaux de cette playlist
today = Aujourd’hui
yesterday = Hier

## The player: the small main window

suggest-connecting = Connectez Spotify pour commencer
suggest-finding = Trouvez la musique avec ML
suggest-playing = Appuyez sur lecture
seek-to = Position : { $time } / { $length }
volume-percent = Volume : { $percent } %
volume-short = VOL { $percent }
playing-local = LOCAL
bitrate = { $rate } kbit/s
shuffle-switch = ALÉATOIRE
repeat-switch = RÉPÉTER
repeat-one-switch = RÉP. 1
add-files-button = Ajouter

## Messages that scroll through the display of the player for a few seconds

says-allow-playing = Spotify demande encore un OK pour lire
says-adding = Ajout de musique…
says-added = { $count ->
    [one] { $count } morceau ajouté
   *[other] { $count } morceaux ajoutés
}
says-connect-spotify-first = Connectez d’abord Spotify
says-continue-in-browser = Continuez dans votre navigateur
says-spotify-connected = Spotify connecté
says-spotify-disconnected = Spotify déconnecté
says-opening-importer = Ouverture de l’import Last.fm…
says-importer-open = L’import Last.fm est ouvert
says-syncing = Synchronisation avec Spotify…
says-syncing-already = Synchronisation déjà en cours
says-sync-waits = Spotify demande d’attendre. La synchronisation reprendra plus tard
says-synced = Bibliothèque Spotify synchronisée
says-exported = Bibliothèque exportée vers { $file }
says-restored = { $count ->
    [one] Bibliothèque restaurée : { $count } morceau
   *[other] Bibliothèque restaurée : { $count } morceaux
}
says-merged = { $count ->
    [one] Sauvegarde de { $count } morceau fusionnée
   *[other] Sauvegarde de { $count } morceaux fusionnée
}
says-select-first = Sélectionnez d’abord un morceau

## The playlist, below the player

now-playing = En cours de lecture
all-music = Toute la musique
choose-a-list = Choisissez une liste

## Last.fm, a strip below the player

lastfm-loading = Last.fm : chargement…
lastfm-allow = Last.fm : autorisez Retune dans votre navigateur
lastfm-signed-out = Last.fm : déconnecté, reconnectez-vous
lastfm-not-available = Last.fm : indisponible
lastfm-not-connected = Last.fm : non connecté
lastfm-scrobbling = Last.fm : scrobble en tant que { $name }
lastfm-connected = Last.fm : connecté en tant que { $name }, sans scrobble
scrobble-switch = SCROBBLER
says-lastfm-connected = Last.fm connecté
says-connect-lastfm-first = Connectez d’abord Last.fm

## The preferences

preferences-title = PRÉFÉRENCES
audio-heading = AUDIO
library-heading = BIBLIOTHÈQUE
quality-label = Qualité
play-with-label = Lire avec
volume-label = Volume
albums-label = Albums
counts-label = Compté comme lu
cache-label = Cache audio
sorting-label = Tri
account-label = Compte
language-label = Langue
quality-normal = NORMALE
quality-high = HAUTE
quality-very-high = TRÈS HAUTE
play-with-spotify = APP SPOTIFY
same-volume = MÊME VOLUME POUR TOUS LES MORCEAUX
no-gaps = SANS BLANC ENTRE LES MORCEAUX
percent-played = { $percent } %
at-the-end = À LA FIN
ignore-the = IGNORER « THE » EN DÉBUT DE NOM
add-all-of-spotify = AJOUTER TOUTE MA BIBLIOTHÈQUE SPOTIFY
connect-at-start = CONNECTER AU DÉMARRAGE DE RETROAMP
system-language = SYSTÈME
cache-size = { $size } Go
cache-used = { $used }/{ $limit } Go
less-than-a-bit = moins de 0,1
cache-empty = Vide
cache-clearing = Vidage…
clear-all = TOUT VIDER
clear-others = VIDER LES AUTRES QUALITÉS
account-connected = Connecté
account-not-connected = Non connecté
account-needs-permissions = Autorisations requises
saved-right-away = Chaque modification est enregistrée immédiatement.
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
importer-menu = Import Last.fm…
add-files-menu = Ajouter des fichiers ou dossiers locaux…
export-menu = Exporter la bibliothèque…
restore-menu = Restaurer la bibliothèque…
merge-menu = Fusionner une bibliothèque…
edit-menu = Édition
cut-menu = Couper
copy-menu = Copier
paste-menu = Coller
select-all-menu = Tout sélectionner
view-menu = Présentation
player-menu = Lecteur
controls-menu = Commandes
play-pause-menu = Lecture/Pause
previous-menu = Précédent
next-menu = Suivant
account-menu = Compte
connect-menu = Se connecter à Spotify…
disconnect-menu = Se déconnecter de Spotify
status-looking = Recherche du compte…
status-permissions = Connecté, nouvelles autorisations requises
status-connected = Connecté
status-not-connected = Non connecté
window-menu = Fenêtre
minimize-menu = Placer dans le Dock
close-menu = Fermer
about-text = Retroamp, un petit lecteur pour Retune
ok-button = OK

## Restoring or merging a library, in windows of the system

export-file-name = Bibliotheque Retune.json
restore-button = Restaurer
merge-button = Fusionner
replace-question = Remplacer votre bibliothèque ?
replace-detail = { $count ->
    [one] La sauvegarde ({ $count } morceau, avec ses playlists et ses réglages) remplacera votre bibliothèque. Cette action est irréversible.
   *[other] La sauvegarde ({ $count } morceaux, avec ses playlists et ses réglages) remplacera votre bibliothèque. Cette action est irréversible.
}
replace-button = Remplacer
cancel-button = Annuler

## Get Info: a window about one track

info-title = INFORMATIONS
info-name = Nom
info-artist = Artiste
info-album = Album
info-track = N° de piste
info-genre = Genre
info-time = Durée
info-released = Date de sortie
info-kind = Type
info-plays = Lectures
info-last-played = Dernière fois
info-added = Date d’ajout
info-from = Origine
info-skipped = Ignoré
info-file = Fichier
info-spotify-id = ID Spotify
info-in-library = Bibliothèque
info-rating = Note
info-album-rating = de l’album
info-other-genre = { $genre } (Spotify : { $original })
info-on-disc = { $track } sur le disque { $disc }
info-skipped-why = Lu seulement si vous le choisissez
info-not-in-library = Non. Enregistrez-le pour en voir plus
info-never = Jamais
info-unknown-date = Inconnue
from-file = Fichier local
from-saved-track = Enregistré dans Spotify
from-saved-album = Album enregistré « { $album } »
from-retune = Conservé dans Retune
from-unknown = Synchronisez depuis Spotify pour tout voir

## The library window: names of tabs, lists and columns

library-tab = BIBLIO
my-music = MA MUSIQUE
playlists = PLAYLISTS
view-added = Ajouts récents
view-played = Écoutés récemment
view-most = Les plus écoutés
view-rated = Mieux notés
view-never = Jamais écoutés
column-title = TITRE
column-artist = ARTISTE
column-album = ALBUM
column-genre = GENRE
column-year = ANNÉE
column-track = N°
column-disc = DISQUE
column-time = DURÉE
column-plays = ÉCOUTES
column-rating = NOTE
column-last-played = ÉCOUTÉ LE
column-added = AJOUTÉ LE
column-kind = TYPE
column-kbps = KBIT/S
column-artists = ARTISTES
column-albums = ALBUMS
column-tracks = MORCEAUX
column-release = PARUTIONS
column-type = TYPE
all-genres = { $count ->
    [one] Tous ({ $count } genre)
   *[other] Tous ({ $count } genres)
}
all-artists = { $count ->
    [one] Tous ({ $count } artiste)
   *[other] Tous ({ $count } artistes)
}
all-albums = { $count ->
    [one] Tous ({ $count } album)
   *[other] Tous ({ $count } albums)
}
no-genre = Sans genre
unknown = Inconnu
unknown-artist = Artiste inconnu
unknown-album = Album inconnu

## The library window: the buttons at the bottom, about the selected line

play-button = LIRE
add-button = + AJOUTER
columns-button = COLONNES
open-button = OUVRIR
open-album-button = VOIR L’ALBUM
open-artist-button = VOIR L’ARTISTE
save-track-button = ENREGISTRER
remove-track-button = RETIRER
save-album-button = ENREGISTRER ALBUM
remove-album-button = RETIRER L’ALBUM
follow-switch = SUIVRE
following-switch = ABONNÉ
more-button = PLUS

## The library window: the panel that chooses lists and columns

lists-heading = LISTES
columns-heading = COLONNES
no-room = Colonnes dorées masquées. Cliquez pour les voir.

## The library window: messages next to the buttons at the bottom

says-connect-to-play = Connectez Spotify pour lire ceci
says-added-to-queue = { $count ->
    [one] { $count } morceau ajouté à « { now-playing } »
   *[other] { $count } morceaux ajoutés à « { now-playing } »
}
says-track-saved = Morceau enregistré
says-track-removed = Morceau retiré
says-album-saved = Album enregistré
says-album-removed = Album retiré
says-following = Vous suivez { $name }
says-not-following = Vous ne suivez plus { $name }
says-connect-to-follow = Pour suivre, choisissez « { connect-again } » à gauche
says-type-first = Saisissez d’abord une recherche
says-paste-id-first = Collez d’abord le Client ID
says-address-copied = Copié. Collez-le sur le site de Spotify.
says-waiting-for-browser = En attente de Spotify dans le navigateur…
says-searching = Recherche…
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

search-button = RECHERCHER
search-hint = Saisissez un nom ci-dessus, puis cliquez sur { search-button }.
searches = RECHERCHES RÉCENTES
following = ABONNEMENTS
connect-again = Se reconnecter
back-button = ◂ RETOUR
releases = { $count ->
    [one] { $count } parution
   *[other] { $count } parutions
}
releases-and-mine = { releases }, { $mine } dans votre bibliothèque
type-album = Album
type-single = Single
type-compilation = Compilation
kind-of-file = Fichier audio { $format }
saved-mark = À MOI

## The library window: connecting Spotify, in four steps

connect-heading = CONNECTEZ SPOTIFY POUR COMMENCER
connect-step-1 = 1. Créez votre propre app gratuite sur le site de Spotify.
connect-step-1-details = { "   " }Choisissez « Web API ». Redirect URI : { $address }
open-site-button = OUVRIR LE SITE
copy-address-button = COPIER L’URI
connect-step-2 = 2. Collez ici son Client ID.
paste-button = COLLER
connect-step-3 = 3. Autorisez Retune dans le navigateur, puis revenez.
connect-note = Non connecté. La lecture nécessite Spotify Premium.
allow-heading = ENCORE UNE ÉTAPE
allow-why = Spotify demande encore une fois avant que Retune puisse lire de la musique.
allow-how = Autorisez-le dans le navigateur, puis revenez.
allow-button = AUTORISER LA LECTURE
later-button = PLUS TARD

## What Retune itself reports, about reading the library from Spotify

nothing-to-review = Il n’y a rien à vérifier.
review-expired = La liste à vérifier a changé entre-temps. Rouvrez-la.
sync-failed = Retune n’a pas pu synchroniser Spotify ; votre bibliothèque n’a pas changé. Le réseau bloque peut-être Spotify. Essayez un autre réseau ou un VPN, puis synchronisez à nouveau.
syncing-tracks = Synchronisation des morceaux enregistrés…
syncing-albums = Synchronisation des albums enregistrés…
syncing-shows = Synchronisation des podcasts enregistrés…
syncing-episodes = Synchronisation des épisodes enregistrés…
syncing-audiobooks = Synchronisation des livres audio enregistrés…
saving-library = Enregistrement de la bibliothèque…
synced-without-genres = Importé sans genres (limite de requêtes Spotify) – les genres seront complétés lors d’une prochaine synchronisation.
sync-partial = Import partiel. { $next }
sync-partial-progress = Import partiel ({ $progress }). { $next }
partial-goes-on = Reprise automatique : { $time }.
partial-quota = Le quota du Development Mode de Spotify est épuisé. Synchronisez à nouveau quand Spotify l’aura réinitialisé.
partial-later = Pour terminer, choisissez plus tard { file-menu } > { sync-menu }.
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
progress-pending = { $section ->
    [albums] albums en attente
    [shows] podcasts en attente
    [episodes] épisodes en attente
    [audiobooks] livres audio en attente
   *[tracks] morceaux en attente
}

## What Retune itself reports, about Spotify and playing

client-id-missing = Le Client ID Spotify manque
connection-changed = Compte Spotify changé. Réessayez
sign-in-running = Spotify attend déjà dans le navigateur
sign-in-port-taken = Le port { $port } est utilisé par un autre programme
sign-in-timed-out = Pas de réponse dans le navigateur
sign-in-denied = Accès à Spotify refusé
sign-in-failed = Échec de la connexion à Spotify
sign-in-expired = Spotify déconnecté. Reconnectez-vous
account-mismatch = Autre compte Spotify. Réessayez
permissions-missing = Reconnectez Spotify : autorisations requises
browser-not-opened = Le navigateur ne s’est pas ouvert
sign-in-inaccessible = Identifiants Spotify inaccessibles
spotify-unreachable = Spotify est injoignable
spotify-unavailable = Problème chez Spotify. Réessayez plus tard
spotify-limited = Spotify demande d’attendre
spotify-limited-until = Spotify demande d’attendre. Reprise : { $time }
quota-used-up = Quota Spotify épuisé
quota-used-up-until = Quota Spotify épuisé. Reprise : { $time }
spotify-refused = Spotify a refusé (HTTP { $status })
change-uncertain = Vérifiez dans Spotify si cela a marché
playback-rejected = La lecture nécessite Spotify Premium
playback-reauthorized = Lecture à nouveau autorisée. Réessayez
built-in-unavailable = Retroamp ne peut pas lire Spotify
built-in-restarting = Redémarrage du lecteur…
built-in-stopped = Le lecteur s’est arrêté de façon inattendue
file-playback-unavailable = Fichiers illisibles pour l’instant
no-spotify-device = Ouvrez d’abord l’app Spotify
no-audio-device = En pause : aucun périphérique audio
audiobooks-unsupported = Livres audio pas encore pris en charge
track-unavailable = Indisponible : { $name }
nothing-playing = Aucune lecture en cours
no-track-chosen = Choisissez un morceau à lire
nothing-to-play = Rien à lire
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
volume-not-applied = Volume enregistré, mais pas appliqué : { $cause }
repeat-not-applied = Répétition enregistrée, non appliquée : { $cause }
playback-not-resumed = Impossible de reprendre la lecture : { $cause }

## What Retune itself reports, about the library

change-not-saved = La modification n’a pas pu être enregistrée
recovery-required = Bibliothèque à réparer : redémarrez Retroamp
library-busy = Bibliothèque occupée. Réessayez bientôt
track-not-in-library = Ce morceau n’est plus dans la bibliothèque
import-running = Ajout de fichiers déjà en cours
files-not-added = { $count ->
    [one] Impossible d’ajouter { $file }
   *[other] { $count } fichiers non ajoutés, dont { $file }
}
sync-before-removing = Synchronisez d’abord depuis Spotify

## What Retune itself reports, about Last.fm, files and starting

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

backup-retune = Sauvegarder Retune…
restore-retune = Restaurer Retune…
backup-saved = Sauvegarde vérifiée et enregistrée, sans fichiers audio ni identifiants.
restore-detail = { $date } · { $count } titres{ $account }. Remplacer toutes les données de Retune, y compris les imports en cours ? Retroamp va quitter. Rouvrez-le pour terminer. Une copie sera conservée dans le dossier de données.
backup-label = Sauvegarde Retune

relink-folder = Relier le dossier de musique…
relink-detail = Correspondances { $matched }. Introuvables { $missing }. Conflits { $conflicts }. Seuls les liens trouvés changent. Aucun fichier déplacé ou copié.
relink-done = { $count } titres reliés.
relink-action = Relier

relink-question = Des fichiers audio sont introuvables. Choisir un dossier de musique maintenant ?
