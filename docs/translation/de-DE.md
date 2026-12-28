# German (de-DE) glossary for Retune and Retroamp

The translator's working memory for German. Read it before every batch; extend it
whenever something new is settled. Later languages copy this structure:
voice, form, vocabulary, per-player differences, avoid list, open questions.

## Voice

- Written by a German who loves music and remembers early iTunes and Winamp:
  plain, warm, exact. No marketing tone, no anglicised syntax.
- Retune: calm, tidy, collector's language (iTunes 4–8 era, German edition).
- Retroamp: terse, playful, uppercase where the skin shouts. Fewer words, never
  cryptic abbreviations unless the original skin used them too (ML, PL, FM, VOL).
- Translate what the text does. Rewrite whole sentences when German puts it
  differently.

## Form of address

**du**, lowercase (*du, dein, dich*), as Spotify and Last.fm do in German. Both
services appear right next to our text (sign-in, sync, scrobbling); a formal
*Sie* beside Spotify's *du* would read like two companies talking.

Prefer wording that needs no address at all: infinitive commands for buttons
and menus (*Titel hinzufügen*), passive or impersonal status (*Wird
synchronisiert …*, *Keine Titel gefunden.*). Use *du* only where a sentence
genuinely speaks to the person (*Melde dich bei Spotify an, um …*).

Confirmed by the user (2026-12-28).

**Rule for every later language:** each language and region (xx-YY) gets its
own decision, based on how music and consumer apps address people there, with
the reason recorded in its glossary. Informal address is only the starting
point where that convention leaves the choice open. The question may not be a
pronoun at all (for example the politeness level in Japanese), and regions of
one language may differ.

## Form and typography

| Topic | Rule | Example |
| --- | --- | --- |
| Capitals | German sentence case; nouns capitalised, no English Title Case | *Zur Playlist hinzufügen* |
| Menu items, buttons | Infinitive command | *Informationen*, *Löschen*, *Verbinden …* |
| Headings, tabs, column heads | Noun | *Darstellung*, *Wiedergaben* |
| Checkbox labels | Infinitive phrase or noun, no full stop | *Lautstärke angleichen* |
| Explanatory lines | Full sentence with full stop | *Nur auf diesem Mac gespeichert.* |
| Ellipsis (opens a dialog, or ongoing progress) | No-break space (U+00A0) + `…` (U+2026), as in macOS German | *Verbinden …*, *Wird synchronisiert …* |
| Quotes | „…“ (U+201E, U+201C); nested ‚…‘ | „The“ am Anfang ignorieren |
| Dash | Spaced en dash ` – `; track lines in Retroamp keep the skin's ` – ` | *Nightwish – Nemo* |
| Decimals | Comma | *1,3 GB* |
| Thousands | Dot from 5 digits (*12.345*), none for 4 (*2266*); prefer the platform's number formatter | |
| Percent, units | No-break space before | *50 %*, *320 kbit/s*, *2 GB* |
| Bitrate | *kbit/s*, not *kbps* | |
| Dates | *30.07.2004*; short *30. Juli*; Retroamp *30.07.* | |
| Durations | *7:33 Std.* in Retune totals; Retroamp *2:05 h* (`{ $hours }:{ $minutes } h`) | *91 Titel, 7:33 Std.* |
| Uppercase (Retroamp) | Labels are Menlo (monospaced), so Ä Ö Ü ß render; space is counted in characters, all equally wide. In caps write ß as SS (*GRÖSSE*), not ẞ | |
| Fluent selectors on a kind (`$section`) | Nest a `$total` plural inside each variant when a count precedes it | `progress-of` |
| Plurals | German needs `one` and `other` only | `{count, plural, one {# Titel} other {# Titel}}` |
| Counts after *von* | Dative plural: *von 5 Titeln*, *Hörbüchern*, *Einträgen* (Alben, Folgen, Podcasts unchanged) | `{done} von {total, plural, one {# Titel} other {# Titeln}}` |
| Pre-formatted time | *ab {time}* works for both *14:30* and *29. Dez., 14:30*; *nach {time}* does not | |
| Menu references | Quote the item only: *im Menü „{command}“* | |
| Placeholders | Avoid articles or adjective endings that depend on an unknown placeholder; reword with a colon or apposition | *Playlist: {name}* |

## Vocabulary

Same term in both players unless the Retroamp column says otherwise.

| English | Retune | Retroamp | Why / notes |
| --- | --- | --- | --- |
| library (Retune's own) | Mediathek | MEDIATHEK / Mediathek | iTunes German used *Mediathek*; it means a collection you keep, not a shelf you rent. |
| library (on Spotify) | Spotify-Bibliothek | SPOTIFY-BIBL. only if forced | That is Spotify's own German name for it; keeps the two apart. *Meine ganze Spotify-Bibliothek automatisch hinzufügen.* |
| Music (sidebar source) | Musik | Alle Titel (for *All music*) | |
| My music (Retroamp tree) | — | MEINE MUSIK | |
| playlist | Playlist, pl. Playlists (die) | PLAYLISTS | Spotify, Apple Music and most Germans say *Playlist*; *Wiedergabeliste* sounds like 2005 Windows. |
| queue | Warteschlange | the list *Läuft gerade* (`{ now-playing }`); Retroamp never shows *Warteschlange* | Spotify German. Verb: *in die Warteschlange stellen*; menu *Als Nächstes spielen*, *Später spielen*. |
| Now playing | Läuft gerade | Läuft gerade | Shorter and livelier than *Aktuelle Wiedergabe*. |
| track / song (an item) | Titel, pl. Titel | Titel | iTunes German. Counts: *91 Titel*. Avoid *Song* in UI text, *Track* entirely. |
| title / name (column) | Name | TITEL | In Retune the item is already *Titel*, so its name column is *Name* (as in iTunes German); Retroamp has no clash. |
| album | Album, pl. Alben | ALBUM | |
| artist | Interpret, pl. Interpreten | INTERPRET | iTunes German, collector's term. Use it for Spotify artists too, for consistency (*Alben des Interpreten*). |
| album artist | Albuminterpret | | |
| genre | Genre, pl. Genres (das) | GENRE | *No Genre* → *Ohne Genre*; *All (19 Genres)* → *Alle (19 Genres)*. Genre names from data stay as they are. |
| rating / rate | Bewertung / bewerten | BEWERTUNG | Stars: *Sterne*. *Top rated* → *Am besten bewertet*. *from the album* → *vom Album*. |
| play count | *Gespielt* (column heading and column menu, 48 px); Wiedergaben (counts, Get Info), Anzahl der Wiedergaben (prose) | GEHÖRT (column, max 7); Get Info *Wiedergaben* | iTunes German column. *GESPIELT* is 8 letters, one too many for Retroamp. |
| last played / recently played | Zuletzt gespielt | ZULETZT (column); *Zuletzt gehört* (Get Info, max 14); view *Zuletzt gespielt* | *gehört* only where *gespielt* does not fit. |
| recently added | Zuletzt hinzugefügt | | |
| most played | Meistgespielt | | |
| never played | Nie gespielt | | |
| count as played | Als gespielt zählen | | |
| shuffle | Zufallswiedergabe; toggle *Zufällig* | ZUFALL | User playlist names like *Shuffle Rap* are data, never translated. |
| repeat | Wiederholen: *Aus*, *Alle*, *Einen Titel* | SCHLEIFE; repeat one *1 TITEL* | *WIEDERHOLEN* does not fit the skin button; *in Schleife hören* is everyday German. |
| play / pause / stop / next / previous | Wiedergabe, Pause, Stopp, Nächster Titel, Vorheriger Titel | PLAY etc. as icons; text *ABSPIELEN* | *Play* as count → *Wiedergabe(n)*; always ask which. |
| volume | Lautstärke | VOL | *VOL* is hi-fi German. |
| sync | synchronisieren; Synchronisierung | SYNC | Label *Syncing:* → *Synchronisierung:*. Status *Wird synchronisiert …*. |
| import | importieren; Import | IMPORT | Window: *Last.fm-Import*. Local files: *Dateien importieren …*. |
| match (Last.fm entry → track) | zuordnen; Zuordnung | ZUORDNEN | Status: *zugeordnet*, *nicht zugeordnet*, *mehrdeutig*. Candidate → *Vorschlag*. *Use This Track* → *Diesen Titel verwenden*. *Treffer* only for search results. |
| scrobble | scrobbeln; der Scrobble, pl. Scrobbles | SCROBBELN | Last.fm's own German. *scrobbling as {user}* → *scrobbelt als {user}*. |
| local file | lokale Datei; source *Lokale Dateien* | LOKAL | |
| sign in / out (Spotify) | Anmelden / Abmelden | ANMELDEN / ABMELDEN | Spotify German. |
| connect / disconnect (Last.fm, Spotify) | Verbinden … / Trennen | VERBINDEN / TRENNEN | *No Last.fm account* → *Kein Last.fm-Konto*. |
| account | Konto | | |
| preferences | Einstellungen (menu *Einstellungen …*) | EINSTELLUNGEN | macOS German. Tabs: *Darstellung*, *Mediathek*, *Audio*, *Fehler*. |
| search | Suchen; *Search Spotify* → *Spotify durchsuchen* | SUCHEN | |
| Get Info | Informationen | INFO | iTunes German. |
| add to playlist | Zur Playlist hinzufügen … | + HINZU | |
| remove / removed tracks | Entfernen / Entfernte Titel | | Removing from the library ≠ deleting a file: *Aus Mediathek entfernen* vs *Datei löschen*. |
| column browser | Spaltenbrowser | | iTunes German. |
| duration (Time column) | Dauer | ZEIT | |
| release date / year | Erscheinungsdatum / Jahr | JAHR | |
| disc / track number | CD / Nr. | # | |
| gapless playback | Lückenlose Wiedergabe | | *Gapless album playback* → *Alben lückenlos abspielen*. |
| normalize volume | Lautstärke angleichen | | |
| streaming quality | Streamingqualität: *Normal*, *Hoch*, *Sehr hoch* | | |
| audio cache | Audio-Cache | | |
| theme | Design: *System*, *Hell*, *Dunkel* | | |
| text size | Schriftgröße | | |
| log / report a problem | Protokoll / Problem melden | | |
| OK / Cancel | OK / Abbrechen | | |
| backup / restore / merge | Sichern / Wiederherstellen / Zusammenführen | | |
| podcasts / audiobooks | Podcasts / Hörbücher | | |
| shadow (read-only, auto-updated copy of someone else's Spotify playlist) | spiegeln; gespiegelte Playlist; dialog *Playlists spiegeln*; button *Spiegeln* / *Spiegelt …* / *Gespiegelt* | | *Spiegeln* is the everyday German for keeping an updated copy; *Schatten* would be literal and meaningless. |
| read-only | schreibgeschützt | | |
| saved (in the Spotify library) | gespeichert | | Spotify German. |
| episode / show / audiobook | Folge / Podcast / Hörbuch | | Spotify German says *Folge*; *shows* are Podcasts to users. |
| item (unknown kind) | Eintrag, pl. Einträge | | |
| pending (not read yet) | ausstehend | | *Podcasts ausstehend* |
| partial import | Teilweise importiert | | Status opener, then en dash. |
| rate limit (Spotify) | Anfragelimit von Spotify | | |
| Development Mode quota | Development-Mode-Kontingent von Spotify | | *Development Mode* is Spotify's English dashboard term; keep it. |
| review (Last.fm importer) | prüfen; review list → Prüfliste | | |
| Language / Same as the system | Sprache / Systemsprache | | |
| Done (closes dialog) | Fertig | | |
| Discover Weekly / Release Radar | „Dein Mix der Woche“ / „Release Radar“ | | Names German Spotify shows. |
| backup (noun) | Backup | Backup | As in macOS German (Time Machine). Verbs: *exportieren*, *wiederherstellen*, *zusammenführen*. |
| follow / following (artist) | Folgen / Du folgst | FOLGEN / FOLGE ICH; heading *GEFOLGT* | Spotify German. |
| release (album, single, compilation) | Veröffentlichung | VERÖFFENTLICHUNGEN | Types: *Album*, *Single*, *Compilation*. |
| kind (file type) | Art; *{format}-Audiodatei* | ART | iTunes German (*MPEG-Audiodatei*). |
| skipped (plays only when chosen) | Übersprungen; *Nur bei direkter Auswahl* | | |
| search history (Retroamp heading) | | SUCHVERLAUF | Avoids clash with the *SUCHEN* button. |
| unknown artist / album | Ohne Interpret / Ohne Album | same | Parallel to *Ohne Genre*; *Unbekannter Interpret* is too long for Retroamp. |
| Retroamp buttons | | SPIELEN, + DAZU, SPEICHERN, ENTFERNEN, ZUM ALBUM, ZUM INTERPRETEN, MEHR, SPALTEN, ÖFFNEN | Largest group must stay ≤ 40 letters (35 now). |
| saved mark (narrow column) | | MEINS | "Mine" = in the user's library; a real word beats *GESP.* (max 8). |
| in library (Get Info, Retroamp) | | *In Mediathek*: Retune's own library; value *Nein – speichern, um mehr zu sehen* | |
| cache usage (Retroamp) | | `{ $used } von { $limit } GB`; buttons *LEEREN*, *ANDERE QUALITÄTEN LEEREN* | Line ≤ 41 letters without values; *belegt* dropped, the label *Audio-Cache* carries it. |
| Try again / Connect again (short messages) | Erneut versuchen / erneut verbinden | same; cut the lead to a noun phrase: *Playlist geändert. Erneut versuchen* | Retroamp messages ≤ 45 letters, no full stop. |
| Spotify quota (short) | Development-Mode-Kontingent von Spotify | *Spotify-Kontingent* | |
| skipped tracks message | | *Alle diese Titel werden übersprungen* | Matches Get Info *Übersprungen*. |
| Spotify authorization (browser sign-in) | Anmeldung bei Spotify | | *fehlgeschlagen / läuft bereits / hat zu lange gedauert / ist abgelaufen* |
| playback authorization | die Wiedergabe erlauben; *Spotify-Wiedergabe erlauben* | WIEDERGABE ERLAUBEN | |
| Built-in playback | integrierte Wiedergabe | the player | |
| rate limited (requests) | Spotify nimmt (bis {time}) keine Anfragen mehr an | Spotify bittet zu warten | |
| permissions needed | neue Berechtigungen nötig | *Berechtigungen fehlen* (max 24) | |
| Spotify developer terms | Client ID, Redirect URI, Web API | same | English on Spotify's site; quote them „…“. |
| overlay (the user's own details, kept in Retune) | eigene Angaben; *Save Overlay* → *Angaben speichern*; "Your overlay wins" → *In Retune gilt deine Angabe* | | Never say *Overlay* to users. "local overlay" → *lokale Mediathek*. |
| merge tracks / recording | Titel zusammenführen; Zusammenführung; Aufnahme | | Undo → *rückgängig machen* (works on every platform). |
| sequential playback (the row checkbox) | fortlaufende Wiedergabe; include → *bei fortlaufender Wiedergabe abspielen*; exclude → *überspringen* | | Same concept as Get Info *Übersprungen*. |
| Uncategorized (podcasts, audiobooks, dialogs) | Ohne Kategorie | | Music keeps *Ohne Genre*. |
| Show / Podcaster / Author / Book / Chapter / Category | Podcast / Podcaster / Autor / Buch / Kapitel / Kategorie | | Plural: Podcasts, Podcaster, Autoren, Bücher, Kapitel, Kategorien. |
| unfollow (playlist) / follow (artist) | Nicht mehr folgen / + Folgen, ✓ Folge ich | | |
| unsave (in Spotify) | das Speichern aufheben | | |
| membership (where a track comes from) | Herkunft; "Membership unknown" → *Spotify-Status unbekannt* | | |
| artwork | Cover; *Albumcover* | | |
| Library sources (Get Info heading) | Herkunft | Herkunft | |
| diagnostics / log / Copy Logs | Diagnosedaten / Protokoll / Protokoll kopieren | | Bug tab is *Fehler*. |
| Built-in (librespot) / Spotify app (Connect) | Integriert (librespot) / Spotify-App (Connect) | | Label *Abspielen über*. |
| Powered by Last.fm | Mit Daten von Last.fm | | |
| Stored on this Mac only | Wird nur auf diesem Computer gespeichert | | Also on Windows and Linux. |
| ML / PL / FM (Retroamp toggles) | — | ML / PL / FM | Skin glyphs from the original; keep. |

## Menus and standard items (Desktop batch 2)

Platform names follow each system's German UI; `&` marks the Windows/Linux
access key.

| English | macOS | Windows / Linux |
| --- | --- | --- |
| File | Ablage | Datei |
| Edit | Bearbeiten | Bearbeiten |
| View | Darstellung | Ansicht |
| Controls | Steuerung | Steuerung |
| Account | Konto | Konto |
| Window / Help | Fenster / Hilfe | Fenster / Hilfe |
| Quit Retune / Exit | Retune beenden | &Beenden |
| Undo / Redo | Widerrufen / Wiederholen | Rückgängig / Wiederholen |
| Cut / Copy / Paste | Ausschneiden / Kopieren / Einfügen | Aus&schneiden / &Kopieren / &Einfügen |
| Select All | Alles auswählen | Alles &markieren |
| Minimize / Zoom, Maximize | Im Dock ablegen / Zoomen | &Minimieren / Ma&ximieren |
| Close Window | Fenster schließen | Schließen (Win), Fenster &schließen (Linux) |
| Hide Retune / Hide Others / Show All | Retune ausblenden / Andere ausblenden / Alle einblenden | – |
| Zoom In / Out / Actual Size | Vergrößern / Verkleinern / Originalgröße | same |

App items: *Von Spotify synchronisieren* (Sync from Spotify; must equal the
text referenced in notices), *Mediathek einrichten …*, *Last.fm-Import …*,
*Lokale Dateien/Lokalen Ordner hinzufügen …*, *Mediathek exportieren /
wiederherstellen / zusammenführen …*, *Spaltenbrowser ein-/ausblenden*,
*Abwechselnde Zeilenfarben* (zebra), *Player* (the Retune/Retroamp choice),
*Wiedergabe/Pause*, *Leertaste*, *Mit Spotify verbinden …*, *Verbindung
trennen*, *Verbunden* / *Nicht verbunden*, *Über Retune*.
Window titles use a spaced en dash: *Retune – Mediathek*.
Notices name a menu item by its quoted text only (*im Menü „{command}“*), never
by a platform-specific path.

## Error messages (Desktop)

Calm, three parts: what failed, what stayed as it was, what to do. Fixed
endings, so every message ends the same way:

| English | German |
| --- | --- |
| Couldn't X. | *X konnte nicht … werden.* (subject first: *Die Playlist konnte nicht geladen werden.*) |
| Couldn't confirm X. | *Ob X, ließ sich nicht bestätigen.* |
| Your library is unchanged. | *Die Mediathek bleibt unverändert.* |
| Playback is unchanged. | *Die Wiedergabe bleibt unverändert.* |
| Existing X are unchanged. | *Die bisherigen X bleiben unverändert.* |
| Try again. | *Versuche es noch einmal.* (button *Erneut versuchen*) |
| Refresh your library and try again. | *Aktualisiere die Mediathek und versuche es noch einmal.* |
| Refresh Spotify and try again. | *Aktualisiere Spotify und versuche es noch einmal.* |
| Try another network or VPN, then retry. | *Versuche es in einem anderen Netzwerk oder mit VPN noch einmal.* |

Status line (Desktop): *Synchronisiert vor {sinceSync}*, *Nächste
Synchronisierung in {untilSync}*, *Noch nie synchronisiert*. Durations inside
should be German (*2 Std. 5 Min.*), not *2h 5m*.

## Last.fm importer (Desktop, Dec 2026)

| English | German | Notes |
| --- | --- | --- |
| batch (one album or group of tracks to review) | Stapel | *Stapel archivieren / ignorieren / überspringen / fortsetzen*; *Eigener Stapel* |
| import queue | Warteschlange | |
| accept (user approves a batch) / apply (written to the library) | annehmen / übernehmen | *Alle Importe annehmen*; *Retry Apply* → *Erneut übernehmen* (button name, quoted the same in messages) |
| match (noun) / map, mapped / unmapped | Zuordnung / zuordnen, zugeordnet / nicht zugeordnet | *Treffer* stays reserved for search results |
| source track / row (a Last.fm track) | Last.fm-Titel / Last.fm-Zeile | |
| count merge (several Last.fm names → one Spotify track) | Zusammenzählung; label *ZUSAMMENGEZÄHLT* | |
| play-count strategy: Sum / Use highest / Zero | Zählweise: *Summe* / *Höchsten Wert* / *Null* | |
| historical play counts | frühere Wiedergabezahlen | |
| confidence: Likely / Low / Unmatched / Multiple matches | Wahrscheinlich / Unsicher / Nicht zugeordnet / Mehrere Möglichkeiten | |
| release kinds: Same songs / Superset / Unclassified | Gleiche Titel / Mehr Titel / Unklar | |
| show/hide flow | Herkunft zeigen / ausblenden | |
| control mode, native controls | Tastatursteuerung, Bedienelemente | |
| Singles (batch of tracks without album) | Einzeltitel | |
| additional matches (adding an album) | *Zusätzliche Zuordnungen: {change}* | Not "knapp": it counts extra matches. |
| followers | *Follower: {count}* | Works with short numbers such as 1,2 Mio. |
| `{label}:` | `{label}:` | |

## Avoid

- *Track*, *Song*, *Wiedergabeliste*, *Künstler* (one name per thing: see table).
- *matchen*, *gematcht*, *Match*.
- *Sie*, and *Ihr/Ihre* in any case.
- *Bitte* in every message; one per dialog at most, usually none.
- *erfolgreich* in success messages (*Import abgeschlossen*, not *erfolgreich importiert*).
- Title Case, English quotes "…", `...` three dots, *kbps*, decimal points.
- Translating user data: playlist names, genre names, album and artist names.

## Open questions

None open.

## Working agreement

- The user does not speak German and leaves the German choices to the
  translator; the frontend sessions may object only on technical grounds.
- The translator may open pull requests for this glossary from
  `i18n/glossary-de` into `feat/typed-failures-for-i18n` (never `main`).
  The coordinating session reviews and merges them.

## Settled questions

- Retroamp font (2026-12-28): labels use Menlo, not a pixel font; only the
  clock digits are hand-drawn. Umlauts and ß are fine; count characters.
- {detail} in partial-import notices (2026-12-28, Desktop): always "{done} von
  {total}" or "… ausstehend", so the dative plural after *von* is safe.
