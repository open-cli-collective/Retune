# French (fr-FR) glossary for Retune and Retroamp

The translator's working memory for French. Same structure as
[de-DE.md](de-DE.md). Until Quebec (fr-CA) has its own files, these texts serve
it too: where two words are equally good, take the one Quebec also uses.

## Voice

- Written by a French music lover who remembers iTunes 4–8 and Winamp:
  natural, warm, precise. Not a translation of the English or the German.
- Retune: calm collector's language, as in the French iTunes of the 2000s.
- Retroamp: short and playful, uppercase where the skin shouts.

## Form of address

**vous** throughout. French Spotify, Apple's French apps and Last.fm's French
pages all say *vous* to their users, and apps and services in Quebec write
*vous* as well, although people there say *tu* sooner than in France (all from
memory; their pages were not checked for this decision). *Tu* would sound like a
youth brand.

As in German, avoid direct address where you can: infinitives for buttons and
menus (*Ajouter à la bibliothèque*), impersonal status lines (*Synchronisation…*,
*Impossible de …*). Instructions use the imperative with *vous*
(*Réessayez.*, *Connectez-vous à Spotify.*).

**Rule for every later language** (from de-DE): each language and region
decides its own form, from how music and consumer apps address people there.

## Form and typography

| Topic | Rule | Example |
| --- | --- | --- |
| Capitals | Sentence case; only the first word and proper names | *Ajouter à la bibliothèque* |
| Menu items, buttons | Infinitive | *Lire les informations*, *Se connecter…* |
| Colon, % and units | No-break space (U+00A0) before `:`, `%`, `Go`, `h`, `min`, `kbit/s` | *Volume : 50 %* |
| `;` `!` `?` | Narrow no-break space (U+202F) before in Retune; plain U+00A0 in Retroamp, whose font lacks U+202F | *Remplacer ?* |
| Quotes | « … » with no-break spaces inside | *« Rock »* |
| Ellipsis | `…` (U+2026) right after the word, no space | *Chargement…* |
| Dash | Spaced en dash ` – ` | *Import partiel – …* |
| Apostrophe | Typographic ’ | *l’album* |
| Decimals / thousands | Comma; narrow space for thousands | *1,3 Go*, *12 345* |
| Storage | *Go* (gigaoctet), never *GB* | *2 Go* |
| Durations | Retune's totals show *7:33 h* (the app formats the time); Retroamp *2 h 05*; *35 min* | |
| Times | `{time}` may be *14:30*, *1:30* or start with a date (*29 déc., 14:30*): put it after a colon, never after *jusqu’à* or *à partir de* | *Reprise : {time}* |
| Plurals | `one` covers 0 and 1 | `{count, plural, one {# morceau} other {# morceaux}}` |
| After *sur* | No case change: *2 sur 5 albums* | |
| Uppercase (Retroamp) | Keep accents in capitals: *É*, *À* | *À LA FIN* |

## Vocabulary

| English | Retune | Retroamp | Why / notes |
| --- | --- | --- | --- |
| library | bibliothèque | BIBLIO (tab, max 11); BIBLIOTHÈQUE elsewhere | iTunes, Apple Music and Spotify all say *bibliothèque*. *BIBLIOTHÈQUE* is 12 letters, one over the tab limit; *biblio* is everyday French. |
| library on Spotify | bibliothèque Spotify | same | |
| playlist | playlist (f.), pl. playlists | PLAYLISTS | Spotify and Apple Music in France. Close call: older iTunes and Quebec say *liste de lecture*; *playlist* is understood there. |
| track | morceau, pl. morceaux | same | iTunes and Apple Music. Avoids the clash with *titre* (title). Spotify says *titre*. |
| title / name (column) | Nom | TITRE | |
| artist | artiste | ARTISTE | |
| album / genre | album / genre | same | |
| rating / rate | note / noter | NOTE | Clearer than old iTunes *classement*. |
| play count | lectures; *Nombre de lectures* | ÉCOUTES (column, max 7); Get Info *Lectures* | |
| last played | Dernière lecture | ÉCOUTÉ LE (column); *Dernière fois* (Get Info, max 14) | |
| recently added / played, most played, top rated, never played | | Ajouts récents, Écoutés récemment, Les plus écoutés, Mieux notés, Jamais écoutés | Spotify France wording. |
| shuffle | lecture aléatoire; *Aléatoire : oui/non* | ALÉATOIRE (9) | |
| repeat | Répéter : tout / non / un morceau | RÉPÉTER; repeat one *RÉP. 1* | |
| queue | file d’attente | « En cours de lecture » list | |
| now playing | En cours de lecture | same | |
| sync | synchroniser; synchronisation; status line *synchro* | same | |
| import | importer; *Import Last.fm* (window and menu) | same | |
| match (Last.fm) | associer; associé / non associé / ambigu | | |
| scrobble | scrobbler; le scrobble | SCROBBLER | Last.fm's own French. |
| local file | fichier local | LOCAL | |
| connect / disconnect | Se connecter / Se déconnecter (Spotify); Connecter (Last.fm) | CONNECTER / DÉCONNECTER | |
| preferences | Préférences | PRÉFÉRENCES | Close call: macOS now says *Réglages*; *Préférences* is what iTunes said and what Windows users also understand. |
| Get Info | Lire les informations | INFORMATIONS | iTunes France. |
| column browser | Navigateur de colonnes | | iTunes France. |
| overlay (own details) | vos informations; *Enregistrer les informations*; About box *Vos modifications restent sur cet ordinateur* | | Never *overlay*. |
| shadow (read-only copy) | miroir; *Créer un miroir*, *Playlists miroirs*, *En miroir* | | |
| merge / recording | fusionner; fusion; enregistrement | | |
| sequential playback | lecture continue; include / exclude / *ignorer* | Ignoré | |
| removed tracks | Morceaux retirés | | |
| saved mark | | À MOI | Playful, like *MEINS*. |
| follow / following | Suivre / Abonné | SUIVRE / ABONNÉ; heading ABONNEMENTS | Spotify France. |
| release | parution | PARUTIONS | |
| audiobook / episode / chapter | livre audio / épisode / chapitre | | |
| Discover Weekly / Release Radar | « Découvertes de la semaine » / « Radar des sorties » | | From memory; a French Spotify user should confirm. |
| rate limit / quota | limite de requêtes; quota du Development Mode de Spotify | Quota Spotify | |
| Spotify developer terms | Client ID, Redirect URI, Web API | same | English on Spotify's site. |
| artwork | pochette | | |

## Menus and standard items

| English | macOS | Windows / Linux |
| --- | --- | --- |
| File / Edit / View | Fichier / Édition / Présentation | Fichier / Édition / Affichage |
| Controls / Account / Window / Help | Commandes / Compte / Fenêtre / Aide | same |
| Quit | Quitter Retune | &Quitter |
| Undo / Redo | Annuler / Rétablir | same |
| Cut / Copy / Paste / Select All | Couper / Copier / Coller / Tout sélectionner | Coupe&r / &Copier / C&oller / &Tout sélectionner |
| Minimize / Zoom / Close | Placer dans le Dock / Réduire/agrandir / Fermer la fenêtre | &Réduire / &Agrandir / Fermer (Win), &Fermer la fenêtre (Linux) |
| Zoom In / Out / Actual Size | Zoom avant / Zoom arrière / Taille réelle | same |

## Error messages

*Impossible de [verbe] …* + what stayed the same + what to do:
*Votre bibliothèque n’a pas changé.* / *La lecture n’a pas changé.* /
*Réessayez.* / *Actualisez votre bibliothèque, puis réessayez.* /
*Essayez un autre réseau ou un VPN, puis réessayez.*
"Couldn't confirm X" → *Impossible de confirmer [nom d’action]* (*l’ajout de …*).

## Last.fm importer

| English | Translation |
| --- | --- |
| batch | lot |
| import queue | file d’import |
| accept / apply | accepter / appliquer; *Retry Apply* → *Réappliquer* |
| match (noun) / map / unmapped | correspondance / associer / non associé |
| source track / row | morceau Last.fm / ligne Last.fm |
| count merge | cumul; label *CUMUL* |
| Sum / Use highest / Zero | Somme / Le plus élevé / Zéro |
| Likely / Low / Multiple matches | Probable / Faible / Plusieurs possibilités |
| Same songs / Superset / Unclassified | Mêmes morceaux / Plus de morceaux / Non classé |
| show/hide flow | Afficher / Masquer l’origine |
| control mode | mode clavier |
| Singles (batch) | Morceaux isolés |
| additional matches | Correspondances supplémentaires : {change} |
| followers | *Abonnés : {count}* |
| `{label}:` | `{label} :` (no-break space) |

## Quoting buttons

- Messages that name a button quote its exact text (*Accept All Imports*, *Retry Apply*, *Import full album*).

## Avoid

- *Titre* for a track, *chanson*, *liste de lecture* (see playlist), *tu*.
- *Overlay*, *shadow*, *matcher*.
- English quotes, `...`, a space before `…`, *GB*, *kbps*.

## Unsure: for a native speaker to check

- *playlist* vs *liste de lecture* for Quebec.
- *Préférences* vs *Réglages*.
- *miroir* for shadow playlists.
- The Spotify France names of Discover Weekly and Release Radar.
- Retroamp: *BIBLIO*, *À MOI*, *RÉP. 1*, *ÉCOUTÉ LE*.
