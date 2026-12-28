# Italian (it-IT) glossary for Retune and Retroamp

The translator's working memory for Italian. Same structure as
[de-DE.md](de-DE.md).

## Voice

- Written by an Italian music lover who remembers iTunes and Winamp: warm,
  plain, never bureaucratic. Not a translation of the English or the German.
- Retune: calm collector's language. Retroamp: short, playful, uppercase where
  the skin shouts.

## Form of address

**tu** throughout. Spotify Italia and Apple's Italian apps say *tu* to their
users (from memory; their pages were not checked for this decision). *Lei*
belongs to banks and public offices and would make a music player sound stiff.

Buttons and menus use the imperative singular, as Italian software does
(*Aggiungi alla libreria*, *Riprova*). Errors start with *Impossibile …*. Status
lines are nouns (*Sincronizzazione…*, *Caricamento…*).

**Rule for every later language** (from de-DE): each language and region
decides its own form, from how music and consumer apps address people there.

## Form and typography

| Topic | Rule | Example |
| --- | --- | --- |
| Capitals | Sentence case | *Aggiungi alla libreria* |
| Quotes | “ … ” (Apple's Italian style); « » only in print | *“Rock”* |
| Ellipsis | `…` (U+2026) right after the word | *Caricamento…* |
| Colon | No space before | *Volume: 50%* |
| Percent | No space, as Italian apps write it | *50%* |
| Units | No-break space | *2 GB*, *320 kbps*, *35 min* |
| Apostrophe | Typographic ’ | *l’album* |
| Decimals | Comma | *0,1* |
| Durations | Retune's totals show *7:33 h* (formatted by the app); Retroamp *2 h 05 min* | |
| Times | `{time}` may be *14:30*, *1:30* or start with a date: put it after a colon, never after *dalle* or *fino alle* | *Ripresa: {time}* |
| Invariable plurals | *album*, *podcast*, *file*, *playlist* do not change | *3 album* |
| Plurals | `one` and `other` | `{count, plural, one {# brano} other {# brani}}` |

## Vocabulary

| English | Retune | Retroamp | Why / notes |
| --- | --- | --- | --- |
| library | libreria | LIBRERIA | iTunes and Spotify Italia. |
| library on Spotify | libreria Spotify | same | |
| playlist | playlist (f., invariable) | PLAYLIST | Italian iTunes already said *playlist*. |
| track | brano, pl. brani | BRANI | iTunes and Spotify Italia. |
| title / name (column) | Nome | TITOLO | |
| artist / album / genre | artista, pl. artisti / album / genere | same | |
| rating / rate | valutazione / valutare | VALUTAZIONE | iTunes. |
| play count | riproduzioni; *Numero di riproduzioni*; column heading *Ascolti* | ASCOLTI (column, max 7); Get Info *Riproduzioni* | |
| last played | Ultima riproduzione | ULTIMO ASCOLTO | |
| views | | Aggiunti di recente, Ascoltati di recente, I più ascoltati, Meglio valutati, Mai ascoltati | |
| shuffle | casuale; *Casuale: sì/no* | CASUALE | |
| repeat | Ripeti: tutto / no / un brano | RIPETI; repeat one *RIP. 1* | |
| queue | coda | “In riproduzione” list | |
| now playing | In riproduzione | same | |
| sync | sincronizzare; sincronizzazione | same | |
| import | importare; *Importazione da Last.fm*; menu *Importa da Last.fm…* | same | |
| match (Last.fm) | abbinare; abbinato / non abbinato / ambiguo | | |
| scrobble | scrobbling; *fare lo scrobbling* | SCROBBLING | Last.fm keeps the English word. |
| local file | file locale | LOCALE | |
| connect / disconnect | Connetti / Disconnetti; sign in *accedere* | CONNETTI / DISCONNETTI | |
| preferences | Preferenze | PREFERENZE | iTunes. macOS now says *Impostazioni*. |
| Get Info | Ottieni informazioni | INFORMAZIONI | iTunes. |
| column browser | Browser colonne | | |
| player | player | Player | Common in Italian. |
| overlay | i tuoi dati; *Salva dati* | | |
| shadow | copia specchio; *Playlist specchio*; a playlist that has one: *Con copia specchio* | | |
| merge / recording | unire; unione; registrazione | | |
| sequential playback | riproduzione continua; exclude → *saltare* | Saltato | |
| removed tracks | Brani rimossi | | |
| follow | Segui / Segui già | SEGUI / SEGUI GIÀ; heading SEGUITI | Spotify Italia. |
| release | uscita | USCITE | |
| single / compilation | singolo / compilation | | |
| audiobook / episode / chapter | audiolibro / episodio / capitolo | | |
| Discover Weekly / Release Radar | kept in English | | From memory, Spotify Italia keeps both names. Confirm. |
| saved mark | | MIO | Playful, like *MEINS*. |
| rate limit / quota | limite di richieste; quota della Development Mode di Spotify | Quota di Spotify | |
| artwork | copertina | | |

## Menus and standard items

| English | macOS | Windows / Linux |
| --- | --- | --- |
| File / Edit / View | Archivio / Composizione / Vista | File / Modifica / Visualizza |
| Controls / Account / Window / Help | Controlli / Account / Finestra / Aiuto | same |
| Quit | Esci da Retune | &Esci |
| Undo / Redo | Annulla / Ripeti | same |
| Cut / Copy / Paste / Select All | Taglia / Copia / Incolla / Seleziona tutto | Ta&glia / &Copia / I&ncolla / Seleziona &tutto |
| Minimize / Zoom / Close | Contrai / Zoom / Chiudi finestra | Ri&duci a icona / Ingr&andisci / Chiudi (Win), C&hiudi finestra (Linux) |
| Zoom In / Out / Actual Size | Ingrandisci / Riduci / Dimensioni reali | same |

## Error messages

*Impossibile …* + what stayed the same + what to do:
*La tua libreria non è cambiata.* / *La riproduzione non è cambiata.* /
*Riprova.* / *Aggiorna la libreria e riprova.* /
*Prova un’altra rete o una VPN e riprova.*

## Last.fm importer

| English | Translation |
| --- | --- |
| batch | gruppo |
| import queue | coda di importazione |
| accept / apply | accettare / applicare; *Retry Apply* → *Riapplica* |
| match (noun) / map / unmapped | abbinamento / abbinare / non abbinato |
| source track / row | brano Last.fm / riga Last.fm |
| count merge | somma; label *SOMMATI* |
| Sum / Use highest / Zero | Somma / Usa il più alto / Zero |
| Likely / Low / Multiple matches | Probabile / Bassa / Più opzioni |
| Same songs / Superset / Unclassified | Stessi brani / Più brani / Non classificato |
| show/hide flow | Mostra / Nascondi origine |
| control mode | modalità tastiera |
| Singles (batch) | Brani singoli |
| additional matches | Abbinamenti aggiuntivi: {change} |
| followers | *Follower: {count}* |

## Quoting buttons

- Messages that name a button quote its exact text (*Accept All Imports*, *Retry Apply*, *Import full album*).

## Avoid

- *Canzone* for every track (*brano* covers classical and spoken word too),
  *traccia* except for the track number, *Lei*.
- *Overlay*, *shadow*, *matchare*.
- English quotes, `...`.

## Unsure: for a native speaker to check

- Whether Spotify Italia translates Discover Weekly and Release Radar.
- *Preferenze* vs *Impostazioni*.
- *copia specchio* for shadow playlists.
- macOS menu names *Archivio*, *Composizione*, *Contrai* (from memory of older macOS).
- Retroamp: *MIO*, *RIP. 1*, *Vale come ascolto*, *+ AGGIUNGI* next to *SALVA*.
