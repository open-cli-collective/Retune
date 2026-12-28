# Japanese (ja-JP) glossary for Retune and Retroamp

The translator's working memory for Japanese. Same structure as
[de-DE.md](de-DE.md). **Needs a native speaker's review more than any language
so far**: the choices below follow Apple's and Spotify's Japanese conventions
as remembered, not as checked.

## Voice

- Written by a Japanese music lover who used iTunes and Winamp: friendly, tidy,
  never stiff. Not a translation of the English or the German.
- Retune: the calm, polite register of Apple's Japanese software.
- Retroamp: short labels. The skin's capitals have no Japanese equivalent, so
  labels are written in katakana or kanji. Latin names in labels (SPOTIFY,
  RETROAMP, SCROBBLE) stay in capitals.

## Form of address

**Polite です／ます** for every sentence: messages, explanations, errors.
Apple Japan and Spotify Japan write this way (from memory). The plain form
(だ／である) would read as curt, and honorific keigo beyond です／ます as
distant. The user is not addressed with a pronoun; *あなた* appears only once,
where it is unavoidable (*Retuneではあなたの設定が優先されます*).

Buttons and menus use short noun or verb-stem forms, as Japanese software does
(*追加*, *再生*, *情報を見る*, *環境設定…*). Requests use *～してください*, and
"Try again" is *もう一度お試しください*.

**Rule for every later language** (from de-DE): each language and region
decides its own form, from how music and consumer apps address people there.

## Form and typography

| Topic | Rule | Example |
| --- | --- | --- |
| Times | `{time}` may start with a date; 〜まで and 〜以降 follow it and work in every form | *{time}まで* |
| Side-by-side values | Put a separate value in full-width parentheses | *（ほかの音質：0.2 GB）* |
| Punctuation | 、 and 。 | *変更はすぐに保存されます。* |
| Quotes | 「 」 | *「Rock」* |
| Parentheses | Full-width （ ） around Japanese, half-width around Latin-only content | *すべて（3ジャンル）* |
| Colon in labels | Full-width ： | *最後に再生：{lastPlayed}* |
| Ellipsis | `…` (U+2026) after the word | *読み込み中…* |
| Spaces | None between Japanese and Latin words or numbers, as Apple writes | *Spotifyに接続* |
| Units | Space before GB and kbps; none before %, 分, 時間, 曲 | *2 GB*, *50%*, *35分*, *12曲* |
| Counters | 曲 (tracks), 枚 (albums), 人 (artists), 冊 (books), 件 (items) | *3枚のアルバム* |
| Slash for "x of y" | Full-width ／ | *20／214曲* |
| Plurals | Only `other` | `{count, plural, other {#曲}}` |
| Retroamp width | Japanese characters are 1.66 Latin letters wide; limits checked with that factor | |
| Windows access keys | Appended in parentheses, as Japanese Windows does; only in the Windows/Linux variant of a PLATFORM() selector, because macOS would show *(T)* | *切り取り(&T)* |

## Vocabulary

| English | Retune | Retroamp | Why / notes |
| --- | --- | --- | --- |
| library | ライブラリ | ライブラリ | iTunes, Apple Music, Spotify. |
| playlist | プレイリスト | プレイリスト | |
| track | 曲 (counter 曲) | 曲 | iTunes. |
| title / name (column) | 名前 | タイトル | |
| artist / album / genre | アーティスト / アルバム / ジャンル | same | |
| rating | 評価 | 評価 | |
| play count | 再生回数 | 再生回数 | |
| last played | 最後に再生 | 最終再生 (column) | |
| views | | 最近追加した項目, 最近再生した項目, よく聴く曲, 高評価の曲, 未再生の曲 | |
| shuffle / repeat | シャッフル / リピート：すべて／オフ／1曲 | シャッフル / リピート; repeat one *リピート1* | |
| queue | 再生キュー | 「再生中」list | |
| now playing | 再生中 | same | |
| sync | 同期 | same | |
| import / load | **import = 取り込み (取り込む)**; **load = 読み込み (読み込む)**. Never mix them: the importer does both | same | iTunes used 読み込む for importing, but here *Loading…* and *Importing…* must look different. Window and menu *Last.fmから取り込む*. |
| export | 書き出す | | Apple's word. |
| match (Last.fm) | 照合; 一致 / 未一致 / あいまい | | |
| scrobble | Scrobble (Latin, as Last.fm Japan writes it) | SCROBBLE | |
| local file | ローカルファイル | ローカル | |
| sign in / connect | サインイン; 接続 / 接続を解除 | 接続 / 接続解除 | |
| preferences | 環境設定; tab Appearance *外観* (表示 is Show and View) | 環境設定 | iTunes. |
| Get Info | 情報を見る | 情報を見る | iTunes. |
| column browser | カラムブラウザ | | |
| player | プレーヤー | | Apple's spelling. |
| overlay | (your own) 情報; *情報を保存* | | |
| shadow | ミラー; *プレイリストをミラー* | | |
| merge / recording | 統合 / 音源 | | |
| sequential playback | 通常再生; exclude → スキップ | スキップ | |
| removed tracks | 削除した曲 | | |
| follow | フォロー / フォロー中 | same | Spotify. |
| release | リリース; count 作品 | リリース | |
| compilation | オムニバス | オムニバス | *コンピレーション* is too wide for Retroamp. |
| audiobook / episode / chapter | オーディオブック / エピソード / チャプター | | |
| Discover Weekly / Release Radar | kept in English, in 「 」 | | From memory, Spotify Japan keeps the names. Confirm. |
| disc (column) | ディスク | 枚目 | Reads as *2枚目*. |
| saved mark | | 保存済み | |
| quota / rate limit | Development Modeの割り当て; リクエスト制限 | | |
| artwork | アートワーク | | |

## Menus and standard items

| English | macOS | Windows / Linux |
| --- | --- | --- |
| File / Edit / View / Window / Help | ファイル / 編集 / 表示 / ウインドウ / ヘルプ | same |
| Controls / Account | コントロール / アカウント | same |
| Quit | Retuneを終了 | 終了(&X) |
| Undo / Redo | 取り消す / やり直す | same |
| Cut / Copy / Paste / Select All | カット / コピー / ペースト / すべてを選択 | 切り取り(&T) / コピー(&C) / 貼り付け(&P) / すべて選択(&A) |
| Minimize / Zoom / Close | しまう / 拡大／縮小 / ウインドウを閉じる | 最小化(&M) / 最大化(&X) / 閉じる (Win), ウインドウを閉じる(&L) (Linux) |

## Error messages

*～できませんでした。* + *ライブラリは変更されていません。* + *もう一度お試しください。*
"Couldn't confirm X" → *Xを確認できませんでした。* Network: *別のネットワークまたはVPNで、もう一度お試しください。*

## Last.fm importer

| English | Translation |
| --- | --- |
| batch | グループ |
| import queue | 取り込みキュー |
| accept / apply | 承認 / 適用; *Retry Apply* → *もう一度適用* |
| match (noun) / map / unmapped | 照合先・候補 / 照合 / 未照合 |
| source track / row | Last.fmの曲 / Last.fmの行 |
| count merge | 合算 |
| Sum / Use highest / Zero | 合計 / 最大値 / ゼロ |
| Likely / Low / Multiple matches | 可能性が高い / 低い / 複数の候補 |
| Same songs / Superset / Unclassified | 同じ曲 / 曲が多い / 未分類 |
| show/hide flow | 内訳を表示 / 隠す |
| control mode | キーボード操作 |
| Singles (batch of tracks without album) | アルバムなしの曲 |
| batch states: ignored album / artist | 無視したアルバム / 無視したアーティスト (states, not commands) |
| additional matches | 追加の照合：{change} |
| followers | *フォロワー：{count}* |
| `{label}:` | `{label}：` |

## Avoid

- *トラック* for a track, except the track number; *楽曲* (too formal).
- Plain form in messages; *あなた* where it can be avoided.
- Half-width 「」 substitutes, English quotes, `...`.

## Unsure: for a native speaker to check

- The whole file. In particular: *ミラー* for shadow, *通常再生* for sequential
  playback, *音源* for recording, *情報を保存* for Save Overlay.
- Retroamp labels in katakana instead of capitals: *リピート1*, *枚目*, *保存済み*, *オムニバス*.
- Whether Spotify Japan translates Discover Weekly and Release Radar.
- P011 (the "missing tracks" question) uses only the outer count, because
  Japanese needs only the `other` form.
