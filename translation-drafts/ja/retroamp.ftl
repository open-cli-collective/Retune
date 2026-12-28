### Everything that Retroamp says, in English. The other languages translate this.
###
### The comment above a text says where it is, for whoever translates it. "Max 9"
### is the number of letters that its place has room for, whatever the language,
### without those of the values in it. A test checks them. Without one the place grows, or the end is cut off with
### an ellipsis.

## Now and then, in several windows

# Button that starts to connect an account, or connects it again.
# Max 22
connect-button = 接続
# Button that disconnects the account.
disconnect-button = 接続解除
# In place of a list or number that is still being read.
loading = 読み込み中…
# How many tracks a list has.
# Max 14
tracks = { $count ->
   *[other] { $count }曲
}
# At the end of a list: how many tracks, and how long they play, such as "7 tracks, 35:50".
tracks-and-length = { tracks }、{ $length }
# How long a list plays when it is more than an hour, such as "2h 05m". Minutes always have two digits.
hours-and-minutes = { $hours }時間{ $minutes }分
# A list or column of the user's own playlists cannot be opened, because Spotify keeps its tracks to itself.
playlist-not-shared = Spotifyはこのプレイリストの曲を共有していません
# In the column of when a track was played or added.
# Max 14
today = 今日
# Max 14
yesterday = 昨日

## The player: the small main window

# In the display of the empty player, which has no music at all and no Spotify account.
# Max 33
suggest-connecting = Spotifyに接続して始めましょう
# In the display of the empty player: "ML" is what is written on the button that opens the library. Keep ML.
# Max 33
suggest-finding = MLで音楽を探しましょう
# In the display of the player while nothing plays.
# Max 33
suggest-playing = 再生ボタンを押してください
# In the display while someone drags the position in the track, such as "Seek to 1:05 / 3:20".
seek-to = { $time }／{ $length }に移動
# In the display while someone drags the volume.
volume-percent = 音量：{ $percent }%
# Below the display, with the volume from 0 to 100.
# Max 8
volume-short = VOL { $percent }
# Below the display: what plays is a file on this computer. The same place says SPOTIFY for the others.
# Max 10
playing-local = ローカル
# Below the display: how good the sound of the track is, in kilobits per second.
# Max 11
bitrate = { $rate } kbps
# Switch with a light that plays the tracks in random order.
# Max 9
shuffle-switch = シャッフル
# Switch with a light that plays all tracks again and again.
# Max 8
repeat-switch = リピート
# The same switch, when it repeats only the one track. "REP" is short for REPEAT.
# Max 8
repeat-one-switch = リピート1
# Button of the system's window that chooses files and folders to add to the library.
add-files-button = 追加

## Messages that scroll through the display of the player for a few seconds

# Spotify wants another permission before Retroamp may play. The library opens and shows how.
says-allow-playing = 再生にはSpotifyの許可がもう1つ必要です
says-adding = 音楽を追加中…
says-added = { $count ->
   *[other] { $count }曲を追加しました
}
# After someone wants something that needs a Spotify account.
says-connect-spotify-first = 先にSpotifyに接続してください
# Spotify's page is open in the web browser, and the user goes on there.
says-continue-in-browser = ブラウザで続けてください
says-spotify-connected = Spotifyに接続しました
says-spotify-disconnected = Spotifyとの接続を解除しました
# The importer is a window of its own that takes over what was played from Last.fm.
says-opening-importer = Last.fmの取り込みを開いています…
says-importer-open = Last.fmの取り込みは開いています
# Sync: reading the user's library from Spotify.
says-syncing = Spotifyと同期中…
says-syncing-already = すでにSpotifyと同期中です
# Spotify allows only so many questions in a time.
says-sync-waits = Spotifyから待つよう求められました。同期は後で続きます
says-synced = Spotifyライブラリを同期しました
# { $file } is the name of the file.
says-exported = ライブラリを{ $file }に書き出しました
# All music and settings now are those of a backup.
says-restored = { $count ->
   *[other] ライブラリを復元しました：{ $count }曲
}
# The music of a backup was added to the library.
says-merged = { $count ->
   *[other] { $count }曲のライブラリを統合しました
}
# Someone asks for information while no track is selected.
says-select-first = 先に曲を選択してください

## The playlist, below the player

# Name of the list of what is playing, on the button that chooses another list.
# Max 33
now-playing = 再生中
# Name of the list of the whole library. It is also the first of the views in the library window.
# Max 22
all-music = すべての曲
# Next to that button while the lists to choose from are shown.
# Max 30
choose-a-list = リストを選択

## Last.fm, a strip below the player. Scrobbling is what Last.fm calls noting what someone plays

# The line about the account. All of them start with "Last.fm:".
# Max 64
lastfm-loading = Last.fm：読み込み中…
# The user has to agree on the page of Last.fm that is open in the browser.
# Max 64
lastfm-allow = Last.fm：ブラウザでRetuneを許可してください
# Max 64
lastfm-signed-out = Last.fm：サインアウトしました。再接続してください
# This copy of the program cannot use Last.fm.
# Max 64
lastfm-not-available = Last.fm：利用できません
# Max 64
lastfm-not-connected = Last.fm：未接続
# { $name } is the name of the account, with at most 15 letters.
# Max 49
lastfm-scrobbling = Last.fm：{ $name }としてScrobble中
# Max 49
lastfm-connected = Last.fm：{ $name }で接続中、Scrobbleはオフ
# Switch with a light: whether what plays is noted at Last.fm.
scrobble-switch = SCROBBLE
# Messages in the display of the player.
says-lastfm-connected = Last.fmに接続しました
says-connect-lastfm-first = 先にLast.fmに接続してください

## The preferences

# Name of the window, in its title bar.
# Max 40
preferences-title = 環境設定
# Headings of the two parts.
# Max 30
audio-heading = オーディオ
# Max 30
library-heading = ライブラリ
# Names in front of the switches. Quality is that of the sound from Spotify.
# Max 17
quality-label = 音質
# Which program plays the music of Spotify: Retroamp or Spotify's own app.
# Max 17
play-with-label = 再生方法
# Max 17
volume-label = 音量
# In front of the switch NO GAPS BETWEEN TRACKS.
# Max 17
albums-label = アルバム
# In front of how much of a track has to be played to count: 50%, 75%, 90% or AT THE END.
# Max 17
counts-label = 再生回数に数える
# In front of how large the store for music from Spotify may be, such as 5 GB.
# Max 17
cache-label = オーディオキャッシュ
# Max 17
sorting-label = 並べ替え
# Max 17
account-label = アカウント
# In front of the menu that chooses the language.
# Max 17
language-label = 言語
# Switches for the quality. All three are in one line, with at most 45 letters together.
quality-normal = 標準
quality-high = 高音質
quality-very-high = 最高音質
# Switch: Spotify's own app plays the music. The other choice is RETROAMP.
play-with-spotify = SPOTIFYアプリ
# Switch: loud and quiet tracks play equally loud.
# Max 53
same-volume = すべての曲を同じ音量で再生
# Switch: the next track starts without a pause.
# Max 53
no-gaps = 曲間の無音をなくす
# Switches: a track counts as played after that much of it.
# Max 4
percent-played = { $percent }%
# Switch: a track counts as played only when it has ended.
# Max 25
at-the-end = 最後まで
# Switch: The Beatles are sorted under B. The English article is meant, so keep "THE".
# Max 53
ignore-the = 先頭の「THE」を無視
# Switch: everything that is saved in Spotify gets into the library by itself.
# Max 53
add-all-of-spotify = SPOTIFYライブラリをすべて追加
# Switch: connects to Spotify by itself.
# Max 53
connect-at-start = RETROAMP起動時に接続
# First line in the menu of languages: that of the computer. The others are ENGLISH, DEUTSCH and so on.
# Max 20
system-language = システム
# Switches for how large the store for music may be.
# Max 8
cache-size = { $size } GB
# How full the store for music is. It is in one line with both buttons after it, with at most 41 letters together, without the numbers.
cache-used = { $used } / { $limit } GB 使用
# For { $used }, when it is less than that. Write the number as the language does, such as 0,1.
less-than-a-bit = 0.1未満
cache-empty = 空
cache-clearing = 消去中…
# Buttons that delete the stored music: all of it, or what was stored in another quality than the one that is chosen now.
clear-all = すべて消去
clear-others = ほかの音質を消去
# The Spotify account, in front of the button CONNECT or DISCONNECT.
# Max 24
account-connected = 接続済み
# Max 24
account-not-connected = 未接続
# Max 24
account-needs-permissions = 新しい権限が必要
# The line at the bottom of the window.
# Max 76
saved-right-away = 変更はすぐに保存されます。
# The line at the bottom, when Spotify's own app plays.
# Max 76
spotify-app-plays = Spotifyアプリで再生中のため、音質・ギャップ・キャッシュは使われません。

## The menus at the top of the screen, as macOS words them

about-menu = Retroampについて
preferences-menu = 環境設定…
hide-menu = Retroampを隠す
hide-others-menu = ほかを隠す
show-all-menu = すべてを表示
quit-menu = Retroampを終了
file-menu = ファイル
info-menu = 情報を見る
sync-menu = Spotifyから同期
# Opens the window that takes over what was played from Last.fm.
importer-menu = Last.fmから取り込む…
add-files-menu = ローカルファイルまたはフォルダを追加…
export-menu = ライブラリを書き出す…
# Replaces the library with a backup.
restore-menu = ライブラリを復元…
# Adds a backup to the library.
merge-menu = ライブラリを統合…
edit-menu = 編集
cut-menu = カット
copy-menu = コピー
paste-menu = ペースト
select-all-menu = すべてを選択
view-menu = 表示
# In View. In it are the names of the two programs, Retune and Retroamp, to switch between them.
player-menu = プレーヤー
controls-menu = コントロール
play-pause-menu = 再生／一時停止
previous-menu = 前へ
next-menu = 次へ
account-menu = アカウント
connect-menu = Spotifyに接続…
disconnect-menu = Spotifyとの接続を解除
# In the menu Account, only to read: how things are with the account.
status-looking = アカウントを確認中…
status-permissions = 接続済み、新しい権限が必要です
status-connected = 接続済み
status-not-connected = 未接続
window-menu = ウインドウ
minimize-menu = しまう
close-menu = 閉じる
# The text of About Retroamp where the system has no window for that.
about-text = Retroamp – Retuneのための小さなプレーヤー
ok-button = OK

## Restoring or merging a library, in windows of the system

# Name that is suggested for the file of an export. Keep ".json".
export-file-name = Retune Library.json
# Buttons of the window that chooses the file of a backup.
restore-button = 復元
merge-button = 統合
# The question before everything is replaced, and what is below it.
replace-question = ライブラリを置き換えますか？
replace-detail = { $count ->
   *[other] バックアップの{ $count }曲、プレイリスト、設定で現在の内容を置き換えます。この操作は取り消せません。
}
# Answers to the question.
replace-button = 置き換える
cancel-button = キャンセル

## Get Info: a window about one track

# Name of the window, in its title bar.
# Max 40
info-title = 情報を見る
# Names in front of what is known about the track.
# Max 14
info-name = 名前
# Max 14
info-artist = アーティスト
# Max 14
info-album = アルバム
# The number of the track on the album.
# Max 14
info-track = トラック番号
# Max 14
info-genre = ジャンル
# How long it plays.
# Max 14
info-time = 時間
# When the album came out.
# Max 14
info-released = リリース日
# The kind of file, such as MP3.
# Max 14
info-kind = 種類
# How often it was played.
# Max 14
info-plays = 再生回数
# Max 14
info-last-played = 最後に再生
# When it was added to the library.
# Max 14
info-added = 追加日
# Why it is in the library, such as "Local file" or "Saved in Spotify".
# Max 14
info-from = 入手元
# In front of "Plays only when you choose it".
# Max 14
info-skipped = スキップ
# Where the file is.
# Max 14
info-file = ファイル
# Max 14
info-spotify-id = Spotify ID
# In front of "No. Save it to see more".
# Max 14
info-in-library = ライブラリ
# Below the others, in front of five stars.
# Max 13
info-rating = 評価
# After the stars, when the rating is that of the whole album.
# Max 24
info-album-rating = アルバムの評価
# What stands after those names. The library has the genre { $genre }, and Spotify another one.
info-other-genre = { $genre }（Spotifyでは{ $original }）
# The number of a track on an album with more than one disc.
# Max 49
info-on-disc = ディスク{ $disc }の{ $track }曲目
# Max 49
info-skipped-why = 選んだときだけ再生
# Max 49
info-not-in-library = いいえ。保存すると詳細を表示
# It was not played yet.
# Max 49
info-never = なし
# Nobody knows when it was added.
# Max 49
info-unknown-date = 不明
# After "From". More than one of these can follow each other, with a comma between them.
from-file = ローカルファイル
from-saved-track = Spotifyに保存
from-saved-album = 保存したアルバム「{ $album }」
# It is no longer saved in Spotify, but stays in Retune.
from-retune = Retuneに保持
from-unknown = Spotifyから同期するとすべて表示

## The library window: names of tabs, lists and columns

# Tab with the user's own music. The other tab is SPOTIFY.
# Max 11
library-tab = ライブラリ
# Headings in the list on the left. Below them are the views and playlists.
# Max 20
my-music = マイミュージック
# Max 20
playlists = プレイリスト
# Views below MY MUSIC.
# Max 22
view-added = 最近追加した項目
# Max 22
view-played = 最近再生した項目
# Max 22
view-most = よく聴く曲
# Max 22
view-rated = 高評価の曲
# Max 22
view-never = 未再生の曲
# Names of columns.
# Max 14
column-title = タイトル
# Max 14
column-artist = アーティスト
# Max 14
column-album = アルバム
# Max 14
column-genre = ジャンル
# Max 6
column-year = 年
# The number of the track on its album.
# Max 7
column-track = No.
# The number of the disc.
# Max 6
column-disc = 枚目
# How long the track plays.
# Max 6
column-time = 時間
# How often it was played.
# Max 7
column-plays = 再生回数
# Five stars.
# Max 11
column-rating = 評価
# Max 14
column-last-played = 最終再生
# When it was added to the library.
# Max 14
column-added = 追加日
# The kind of file, such as MP3.
# Max 14
column-kind = 種類
# Kilobits per second.
# Max 7
column-kbps = kbps
# Name of the list of artists.
# Max 20
column-artists = アーティスト
# Max 20
column-albums = アルバム
# Name of the list of tracks, and of the column with how many tracks an artist or album has.
# Max 10
column-tracks = 曲
# Name of the list of albums, singles and compilations of an artist.
# Max 20
column-release = リリース
# Whether it is an album, a single or a compilation.
# Max 13
column-type = 種類
# The first line of the lists of genres, artists and albums, which chooses all of them.
# Max 20
all-genres = { $count ->
   *[other] すべて（{ $count }ジャンル）
}
# Max 20
all-artists = { $count ->
   *[other] すべて（{ $count }人）
}
# Max 20
all-albums = { $count ->
   *[other] すべて（{ $count }枚）
}
# In the list of genres: the tracks that have none.
# Max 22
no-genre = ジャンルなし
# In the lists: the name of an artist or album is not known.
# Max 17
unknown = 不明
# Max 17
unknown-artist = 不明なアーティスト
# Max 17
unknown-album = 不明なアルバム

## The library window: the buttons at the bottom, about the selected line. All that are there at one time are in one line, so shorter is better

play-button = 再生
# Puts it after what is already playing. Keep the plus.
add-button = + 追加
# Opens the panel that chooses lists and columns.
columns-button = 列
# Opens the selected album.
open-button = 開く
open-album-button = アルバムを開く
open-artist-button = アーティストを開く
# Saves it in the user's library at Spotify, or takes it out again. PLAY, + ADD, SAVE TRACK, OPEN ALBUM and MORE can be there together, with at most 40 letters.
save-track-button = 保存
remove-track-button = 削除
save-album-button = アルバムを保存
remove-album-button = アルバムを削除
# Switch with a light: whether the user follows this artist on Spotify.
follow-switch = フォロー
following-switch = フォロー中
# Reads more of a long list.
more-button = もっと見る

## The library window: the panel that chooses lists and columns

# Headings in the panel.
# Max 13
lists-heading = リスト
# Max 24
columns-heading = 列
# Below the names of columns, of which some have a gold light, because the window is not wide enough for them.
# Max 53
no-room = 金色の列は表示しきれません。クリックで表示します。

## The library window: messages next to the buttons at the bottom

# Someone wants to play something that is on Spotify.
says-connect-to-play = 再生するにはSpotifyに接続してください
says-added-to-queue = { $count ->
   *[other] { $count }曲を「{ now-playing }」に追加しました
}
says-track-saved = 曲を保存しました
says-track-removed = 曲を削除しました
says-album-saved = アルバムを保存しました
says-album-removed = アルバムを削除しました
# { $name } is an artist on Spotify.
says-following = { $name }をフォローしました
says-not-following = { $name }のフォローをやめました
# The list on the left has a line "Connect again" for this.
says-connect-to-follow = フォローするには左の「{ connect-again }」を選んでください
says-type-first = 先に検索語を入力してください
says-paste-id-first = 先にClient IDを貼り付けてください
# The address is on the clipboard.
says-address-copied = コピーしました。Spotifyのサイトに貼り付けてください。
says-waiting-for-browser = ブラウザでSpotifyを待っています…
says-searching = 検索中…
# How many of all there are the list has so far, such as "20 of 214 tracks".
some-artists = { $shown }／{ $count ->
   *[other] { $count }人のアーティスト
}
some-albums = { $shown }／{ $count ->
   *[other] { $count }枚のアルバム
}
some-tracks = { $shown }／{ $count ->
   *[other] { $count }曲
}
some-releases = { $shown }／{ $count }

## The library window: the Spotify tab

# Button next to the field to search in.
# Max 14
search-button = 検索
# In the empty list, before the first search. SEARCH is that button.
# Max 74
search-hint = 上に名前を入力して、{ search-button }をクリックしてください。
# Headings in the list on the left. Below the first is what the user searched for, and below the second the artists that they follow.
# Max 20
searches = 検索履歴
# Max 20
following = フォロー中
# A line below FOLLOWING that connects the account again, because Spotify wants another permission.
# Max 22
connect-again = 再接続
# Goes back to the last page. Keep the arrow.
# Max 10
back-button = ◂ 戻る
# On the page of an artist: how many albums, singles and compilations there are, and how many of them the user has.
# Max 50
releases = { $count ->
   *[other] { $count }作品
}
# Max 50
releases-and-mine = { releases }（ライブラリに{ $mine }作品）
# In a list of releases: what kind it is.
# Max 13
type-album = アルバム
# Max 13
type-single = シングル
# Max 13
type-compilation = オムニバス
# The kind of a file, such as "MPEG audio file" or "Apple Lossless audio file".
kind-of-file = { $format }オーディオファイル
# In a narrow column: the track is in the user's library.
# Max 8
saved-mark = 保存済み

## The library window: connecting Spotify, in four steps

# Heading.
# Max 60
connect-heading = Spotifyに接続して始めましょう
# "App" is an entry that every user makes on Spotify's site for developers. It costs nothing.
# Max 83
connect-step-1 = 1. Spotifyのサイトで自分用の無料アプリを作成します。
# "Web API" and "Redirect URI" are what Spotify's site calls them, in English only. An address with 30 letters follows. Keep the spaces, which put it below the text of step 1.
# Max 53
connect-step-1-details = { "   " }「Web API」を選択。Redirect URI: { $address }
# Opens Spotify's site in the browser.
# Max 22
open-site-button = サイトを開く
# Copies that address.
# Max 22
copy-address-button = URIをコピー
# "Client ID" is what Spotify's site calls it.
# Max 83
connect-step-2 = 2. そのClient IDをここに貼り付けます。
# Max 11
paste-button = 貼り付け
# Max 83
connect-step-3 = 3. ブラウザでRetuneを許可して、ここに戻ります。
# The line at the bottom. Spotify Premium is what one pays for.
# Max 100
connect-note = 未接続です。再生にはSpotify Premiumが必要です。
# Heading, after the account is connected: one permission is still missing.
# Max 60
allow-heading = あと1ステップ
# Max 98
allow-why = Retuneが音楽を再生する前に、Spotifyがもう一度確認します。
# Max 98
allow-how = ブラウザで許可して、ここに戻ってください。
# Opens that page of Spotify.
# Max 22
allow-button = 再生を許可
# Goes on without it for now.
# Max 22
later-button = 後で

## What Retune itself reports, about reading the library from Spotify. Max does not apply: these scroll through the display of the player

nothing-to-review = 確認する項目はありません。
review-expired = 確認リストが更新されました。もう一度開いてください。
sync-failed = Spotifyと同期できませんでした。キャッシュ済みのライブラリは変更されていません。ネットワークがSpotifyをブロックしている可能性があります。別のネットワークまたはVPNで、もう一度同期してください。
# What is read right now.
syncing-tracks = 保存した曲を同期中…
syncing-albums = 保存したアルバムを同期中…
syncing-shows = 保存したポッドキャストを同期中…
syncing-episodes = 保存したエピソードを同期中…
syncing-audiobooks = 保存したオーディオブックを同期中…
saving-library = ライブラリを保存中…
synced-without-genres = ジャンルなしで取り込みました（Spotifyのリクエスト制限）。ジャンルは今後の同期で補われます。
# Only a part of the library could be read. { $next } is one of the three sentences below.
sync-partial = 一部のみ取り込みました。{ $next }
# The same, with how far each part got, such as "2 of 5 albums, podcasts pending".
sync-partial-progress = 一部のみ取り込みました（{ $progress }）。{ $next }
# { $time } is a time, such as "14:30" or "29 Dec 2026, 14:30".
partial-goes-on = { $time }以降に自動で完了します。
# "Development Mode" is what Spotify calls the limits for apps of one's own.
partial-quota = SpotifyのDevelopment Modeの割り当てを使い切りました。Spotifyがリセットしたら、もう一度同期してください。
# { sync-menu } is the item in the menu File.
partial-later = 完了するには、後で{ file-menu } > { sync-menu }を選んでください。
# One part in { $progress }: how many were read of how many.
progress-of = { $done }／{ $total }{ $section ->
    [albums] 枚のアルバム
    [shows] 件のポッドキャスト
    [episodes] エピソード
    [audiobooks] 冊のオーディオブック
   *[tracks] 曲
}
# One part in { $progress }: it has not begun.
progress-pending = { $section ->
    [albums] アルバムは未処理
    [shows] ポッドキャストは未処理
    [episodes] エピソードは未処理
    [audiobooks] オーディオブックは未処理
   *[tracks] 曲は未処理
}

## What Retune itself reports, about Spotify and playing. The display of the player scrolls, but the library window cuts off what is longer than about 45 letters, so shorter is better

client-id-missing = SpotifyのClient IDがありません
connection-changed = Spotifyアカウントが変わりました。再試行してください
sign-in-running = すでにブラウザでSpotifyを待っています
# { $port } is a number that programs talk through.
sign-in-port-taken = ポート{ $port }を別のプログラムが使用中です
sign-in-timed-out = ブラウザで応答がありませんでした
# The user or Spotify said no in the browser.
sign-in-denied = Spotifyが許可されませんでした
sign-in-failed = Spotifyに接続できませんでした
sign-in-expired = Spotifyからサインアウトしました。再接続してください
# Playing was allowed for another account than the connected one.
account-mismatch = 別のSpotifyアカウントでした。再試行してください
permissions-missing = 新しい権限のためSpotifyに再接続してください
browser-not-opened = ブラウザを開けませんでした
# The sign-in is kept in the safe place of the system for passwords.
sign-in-inaccessible = Spotifyのサインイン情報を読み書きできません
spotify-unreachable = Spotifyに接続できません
spotify-unavailable = Spotifyで問題が発生しています
# Spotify allows only so many questions in a time.
spotify-limited = Spotifyから待つよう求められました
spotify-limited-until = Spotifyから{ $time }まで待つよう求められました
quota-used-up = Spotifyの割り当てを使い切りました
quota-used-up-until = { $time }までSpotifyの割り当てがありません
# { $status } is a number such as 403.
spotify-refused = Spotifyが拒否しました（HTTP { $status }）
# A change, such as saving an album, may have reached Spotify or not.
change-uncertain = Spotifyで反映されたか確認してください
playback-rejected = 再生にはSpotify Premiumが必要です
playback-reauthorized = 再生が許可されました。再試行してください
# Retroamp cannot play music from Spotify by itself.
built-in-unavailable = 現在Spotifyを再生できません
built-in-restarting = プレーヤーを再起動中…
built-in-stopped = プレーヤーが予期せず停止しました
file-playback-unavailable = 現在ファイルを再生できません
# When Spotify's own app is to play.
no-spotify-device = 先にSpotifyアプリを開いてください
no-audio-device = 一時停止：使えるオーディオ機器がありません
audiobooks-unsupported = オーディオブックはまだ再生できません
# { $name } is a track. The next one plays.
track-unavailable = 利用不可：{ $name }
nothing-playing = 何も再生していません
no-track-chosen = 再生する曲を選んでください
nothing-to-play = 再生するものがありません
# "Enabled" is what tracks are that are not skipped.
no-enabled-track = これらの曲はすべてスキップされます
file-not-in-library = このファイルはライブラリにありません
queue-changed = 「{ now-playing }」が変わりました。再試行してください
playlist-changed = プレイリストが変わりました。再試行してください
library-changed = ライブラリが変わりました。再試行してください
playlist-not-found = このプレイリストはもうありません
playback-replaced = 別のものが再生されています
playback-stopped = 再生が停止しました
spotify-was-disconnected = Spotifyとの接続が解除されました
playback-not-started = 再生が始まりませんでした
# { $cause } is another of these texts. The volume is saved, but the player does not follow it yet.
volume-not-applied = 音量は保存済み、未反映：{ $cause }
repeat-not-applied = リピートは保存済み、未反映：{ $cause }
# What played before does not go on.
playback-not-resumed = 再生を続けられません：{ $cause }

## What Retune itself reports, about the library. As short as those about Spotify

change-not-saved = 変更を保存できませんでした
# Files may be damaged after restoring a backup went wrong. Nothing can be saved until then.
recovery-required = Retroampを再起動してライブラリを修復してください
# A sync or an import is changing it.
library-busy = ライブラリを処理中です。少し後で再試行してください
track-not-in-library = この曲はもうライブラリにありません
import-running = すでにファイルを追加中です
# { $file } is the name of the first one.
files-not-added = { $count ->
   *[other] { $count }件のファイルを追加できませんでした（{ $file }など）
}
# Someone removes a track, but nothing was ever synced.
sync-before-removing = 先にSpotifyから同期してください

## What Retune itself reports, about Last.fm, files and starting. As short as those about Spotify

lastfm-storage-failed = Last.fmオフ：Retroampを再起動
lastfm-rejected = Last.fmがこのRetroampを拒否
lastfm-unreachable = Last.fmで問題が発生しています
lastfm-refused = Last.fmが拒否しました
lastfm-sign-in-expired = Last.fmの待機時間切れ。再接続を
lastfm-sign-in-replaced = Last.fmのサインインは中止
lastfm-sign-in-failed = Last.fmに接続できません
importer-not-responding = 先に取り込みウインドウを閉じて
importer-not-opened = 取り込みウインドウが開きません
program-not-installed = 未インストール：{ $program }
program-not-started = { $program }を起動できません
player-already-opening = 別のプレーヤーを起動中です
folder-in-use = 別のRetuneが使用中：{ $folder }
data-not-loaded = Retuneのデータを読めません
library-damaged = ライブラリが壊れていたため空になりました。元のファイル：{ $file }
spotify-sign-in-damaged = Spotifyのサインイン情報が破損。再接続を
spotify-library-not-loaded = Spotifyの音楽を読み込めません
backup-not-written = バックアップを書き込めません
backup-not-read = バックアップを読み込めません
backup-invalid = バックアップでないか破損しています
backup-unsupported = 別バージョンのバックアップです
cache-not-cleared = キャッシュを消去できません
list-comma = { "、" }
