# Spanish (es-ES) glossary for Retune and Retroamp

The translator's working memory for Spanish. Same structure as
[de-DE.md](de-DE.md). Until Latin America (es-419) has its own files, these texts
serve it too: where Spain and Latin America differ equally, take the form both
understand, or reword so that the difference disappears.

## Voice

- Written by a Spanish music lover who remembers iTunes and Winamp: warm,
  direct, never stiff. Not a translation of the English or the German.
- Retune: calm collector's language. Retroamp: short, lively, uppercase where
  the skin shouts.

## Form of address

**tú** throughout. Spotify and Apple Music speak *tú* to Spanish-speaking users
in Spain and in Latin America (from memory; their pages were not checked for
this decision). *Usted* would sound like a bank. *Vos* (Río de la Plata) cannot
serve the other markets.

Buttons and menus use the infinitive (*Añadir a la biblioteca*). Instructions use
the imperative with *tú* (*Inténtalo de nuevo.*, *Conecta Spotify.*). Status lines
use the gerund (*Sincronizando…*) or the impersonal *se* (*Se ha detenido la
reproducción.*).

**Rule for every later language** (from de-DE): each language and region
decides its own form, from how music and consumer apps address people there.

## Form and typography

| Topic | Rule | Example |
| --- | --- | --- |
| Capitals | Sentence case | *Añadir a la biblioteca* |
| Questions, exclamations | Opening ¿ ¡ always | *¿Quitar de Spotify?* |
| Quotes | “ … ” (understood everywhere; « » only in print) | *“Rock”* |
| Ellipsis | `…` (U+2026) right after the word | *Cargando…* |
| Colon | No space before | *Volumen: 50 %* |
| Percent, units | No-break space before (RAE) | *50 %*, *2 GB*, *320 kbps* |
| Decimals | Numbers arrive formatted; Spain writes *0,1* | |
| Bitrate | *kbps*, as Spanish players show it | |
| Durations | Retune's totals show *7:33 h* (formatted by the app); Retroamp *2 h 05 min* | |
| Times | `{time}` may be *14:30*, *1:30* or start with a date: put it after a colon, never after *hasta las* or *a partir de las* | *Reanudación: {time}* |
| Dash | Spaced en dash ` – ` for asides; prefer a colon | *Importación parcial: …* |
| Past tense in messages | Spain's perfect tense (*No se ha podido*), understood everywhere | |
| Plurals | `one` and `other` | `{count, plural, one {# canción} other {# canciones}}` |

## Vocabulary

| English | Retune | Retroamp | Why / notes |
| --- | --- | --- | --- |
| library | biblioteca | BIBLIOTECA | iTunes, Apple Music and Spotify. |
| library on Spotify | biblioteca de Spotify | same | |
| playlist | playlist (f.), pl. playlists | PLAYLISTS | Spotify and Apple Music today. Close call: older iTunes said *lista de reproducción*. |
| track | canción, pl. canciones | same | iTunes, Apple Music and Spotify. |
| title / name (column) | Nombre | NOMBRE | |
| artist / album / genre | artista / álbum, pl. álbumes / género | same | |
| rating / rate | valoración / valorar | VALORACIÓN | |
| play count | reproducciones; *Número de reproducciones*; column heading *Escuchas* (about 8 characters fit) | VECES (column, max 7) | |
| last played | Última reproducción | ÚLTIMA VEZ | |
| views | | Añadidas hace poco, Escuchadas hace poco, Más escuchadas, Mejor valoradas, Nunca escuchadas | |
| shuffle | aleatorio; *Aleatorio: sí/no* | ALEATORIO (9) | |
| repeat | Repetir: todo / no / una canción | REPETIR; repeat one *REP. 1* | |
| queue | cola | “Reproduciendo ahora” list | Spotify. |
| now playing | Reproduciendo ahora | same | |
| add | añadir | AÑADIR | Spain; Latin America says *agregar* but understands *añadir*. |
| sync | sincronizar; sincronización | same | |
| import | importar; *Importación de Last.fm*; menu *Importar de Last.fm…* | same | |
| match (Last.fm) | asociar; asociada / sin asociar / ambigua | | |
| scrobble | scrobble(s); *hacer scrobbling* | SCROBBLE | Last.fm keeps the word. |
| local file | archivo local | LOCAL | *archivo*, not *fichero*: both regions use it. |
| computer | equipo | | Understood in Spain and Latin America, and Windows' own word; avoids *ordenador*/*computadora*. |
| connect / disconnect | Conectar / Desconectar; sign in *iniciar sesión* | CONECTAR / DESCONECTAR | |
| preferences | Preferencias | PREFERENCIAS | iTunes. macOS now says *Ajustes*. |
| Get Info | Obtener información | INFORMACIÓN | iTunes. |
| column browser | Explorador de columnas | | iTunes. |
| overlay | tus datos; *Guardar datos* | | |
| shadow | copia espejo; *Playlists espejo*; a playlist that has one: *Con espejo* | | |
| merge / recording | fusionar; fusión; grabación | | |
| sequential playback | reproducción continua; exclude → *omitir* | Omitida | |
| removed tracks | Canciones quitadas | | |
| follow | Seguir / Siguiendo | SEGUIR / SIGUIENDO | Spotify. |
| release | lanzamiento | LANZAMIENTOS | |
| compilation | recopilatorio | | |
| audiobook / episode / chapter | audiolibro / episodio / capítulo | | |
| Discover Weekly / Release Radar | “Descubrimiento semanal” / “Radar de novedades” | | From memory; to be confirmed. |
| saved mark | | MÍA | Playful, like *MEINS*. |
| rate limit / quota | límite de solicitudes; cuota del Development Mode de Spotify | Cuota de Spotify | |
| artwork | portada | | |
| Try again (short) | Inténtalo de nuevo. | Reintenta | |

## Menus and standard items

| English | macOS | Windows / Linux |
| --- | --- | --- |
| File / Edit / View | Archivo / Edición / Visualización | Archivo / Edición / Ver |
| Controls / Account / Window / Help | Controles / Cuenta / Ventana / Ayuda | same |
| Quit | Salir de Retune | &Salir |
| Undo / Redo | Deshacer / Rehacer | same |
| Cut / Copy / Paste / Select All | Cortar / Copiar / Pegar / Seleccionar todo | Cor&tar / &Copiar / &Pegar / Seleccionar &todo |
| Minimize / Zoom / Close | Minimizar / Zoom / Cerrar ventana | &Minimizar / Ma&ximizar / Cerrar (Win), Ce&rrar ventana (Linux) |
| Zoom In / Out / Actual Size | Ampliar / Reducir / Tamaño real | same |

## Error messages

*No se ha podido …* + what stayed the same + what to do:
*Tu biblioteca no ha cambiado.* / *La reproducción no ha cambiado.* /
*Inténtalo de nuevo.* / *Actualiza tu biblioteca e inténtalo de nuevo.* /
*Prueba con otra red o una VPN e inténtalo de nuevo.*

## Last.fm importer

| English | Translation |
| --- | --- |
| batch | lote |
| import queue | cola de importación |
| accept / apply | aceptar / aplicar; *Retry Apply* → *Volver a aplicar* |
| match (noun) / map / unmapped | coincidencia / asociar / sin asociar |
| source track / row | canción de Last.fm / fila de Last.fm |
| count merge | suma; label *SUMADOS* |
| Sum / Use highest / Zero | Suma / Usar el mayor / Cero |
| Likely / Low / Multiple matches | Probable / Baja / Varias opciones |
| Same songs / Superset / Unclassified | Mismas canciones / Más canciones / Sin clasificar |
| show/hide flow | Mostrar / Ocultar origen |
| control mode | modo teclado |
| Singles (batch) | Canciones sueltas |
| additional matches | Coincidencias adicionales: {change} |
| followers | *Seguidores: {count}* |

## Quoting buttons

- Messages that name a button quote its exact text (*Accept All Imports*, *Retry Apply*, *Import full album*).

## Avoid

- *Pista* for a track (only for the track number), *tema*, *fichero*, *usted*, *vos*.
- *Overlay*, *shadow*, *matchear*.
- English quotes without the opening ¿ ¡ marks, `...`.

## Unsure: for a native speaker to check

- *playlist* vs *lista de reproducción*.
- *Preferencias* vs *Ajustes*.
- The Spotify names of Discover Weekly and Release Radar.
- Retroamp: *VECES*, *MÍA*, *REP. 1*, *Contar como oída*.
