### Japanese. What each text is for, and how long it can be, is in ../en/retroamp.ftl.

## Now and then, in several windows

connect-button = 接続
disconnect-button = 接続解除
loading = 読み込み中…
tracks = { $count ->
   *[other] { $count }曲
}
tracks-and-length = { tracks }、{ $length }
hours-and-minutes = { $hours }時間{ $minutes }分
list-comma = { "、" }
playlist-not-shared = Spotifyはこのプレイリストの曲を共有していません
today = 今日
yesterday = 昨日

## The player: the small main window

suggest-connecting = Spotifyに接続して始めましょう
suggest-finding = MLで音楽を探しましょう
suggest-playing = 再生ボタンを押してください
seek-to = { $time }／{ $length }に移動
volume-percent = 音量：{ $percent }%
volume-short = VOL { $percent }
playing-local = ローカル
bitrate = { $rate } kbps
shuffle-switch = シャッフル
repeat-switch = リピート
repeat-one-switch = リピート1
add-files-button = 追加

## Messages that scroll through the display of the player for a few seconds

says-allow-playing = 再生にはSpotifyの許可がもう1つ必要です
says-adding = 音楽を追加中…
says-added = { $count ->
   *[other] { $count }曲を追加しました
}
says-connect-spotify-first = 先にSpotifyに接続してください
says-continue-in-browser = ブラウザで続けてください
says-spotify-connected = Spotifyに接続しました
says-spotify-disconnected = Spotifyとの接続を解除しました
says-opening-importer = Last.fmの取り込みを開いています…
says-importer-open = Last.fmの取り込みは開いています
says-syncing = Spotifyと同期中…
says-syncing-already = すでにSpotifyと同期中です
says-sync-waits = Spotifyから待つよう求められました。同期は後で続きます
says-synced = Spotifyライブラリを同期しました
says-exported = ライブラリを{ $file }に書き出しました
says-restored = { $count ->
   *[other] ライブラリを復元しました：{ $count }曲
}
says-merged = { $count ->
   *[other] { $count }曲のライブラリを統合しました
}
says-select-first = 先に曲を選択してください

## The playlist, below the player

now-playing = 再生中
all-music = すべての曲
choose-a-list = リストを選択

## Last.fm, a strip below the player

lastfm-loading = Last.fm：読み込み中…
lastfm-allow = Last.fm：ブラウザでRetuneを許可してください
lastfm-signed-out = Last.fm：サインアウトしました。再接続してください
lastfm-not-available = Last.fm：利用できません
lastfm-not-connected = Last.fm：未接続
lastfm-scrobbling = Last.fm：{ $name }としてScrobble中
lastfm-connected = Last.fm：{ $name }で接続中、Scrobbleはオフ
scrobble-switch = SCROBBLE
says-lastfm-connected = Last.fmに接続しました
says-connect-lastfm-first = 先にLast.fmに接続してください

## The preferences

preferences-title = 環境設定
audio-heading = オーディオ
library-heading = ライブラリ
quality-label = 音質
play-with-label = 再生方法
volume-label = 音量
albums-label = アルバム
counts-label = 再生回数に数える
cache-label = オーディオキャッシュ
sorting-label = 並べ替え
account-label = アカウント
language-label = 言語
quality-normal = 標準
quality-high = 高音質
quality-very-high = 最高音質
play-with-spotify = SPOTIFYアプリ
same-volume = すべての曲を同じ音量で再生
no-gaps = 曲間の無音をなくす
percent-played = { $percent }%
at-the-end = 最後まで
ignore-the = 先頭の「THE」を無視
add-all-of-spotify = SPOTIFYライブラリをすべて追加
connect-at-start = RETROAMP起動時に接続
system-language = システム
cache-size = { $size } GB
cache-used = { $used } / { $limit } GB 使用
less-than-a-bit = 0.1未満
cache-empty = 空
cache-clearing = 消去中…
clear-all = すべて消去
clear-others = ほかの音質を消去
account-connected = 接続済み
account-not-connected = 未接続
account-needs-permissions = 新しい権限が必要
saved-right-away = 変更はすぐに保存されます。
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
importer-menu = Last.fmから取り込む…
add-files-menu = ローカルファイルまたはフォルダを追加…
export-menu = ライブラリを書き出す…
restore-menu = ライブラリを復元…
merge-menu = ライブラリを統合…
edit-menu = 編集
cut-menu = カット
copy-menu = コピー
paste-menu = ペースト
select-all-menu = すべてを選択
view-menu = 表示
player-menu = プレーヤー
controls-menu = コントロール
play-pause-menu = 再生／一時停止
previous-menu = 前へ
next-menu = 次へ
account-menu = アカウント
connect-menu = Spotifyに接続…
disconnect-menu = Spotifyとの接続を解除
status-looking = アカウントを確認中…
status-permissions = 接続済み、新しい権限が必要です
status-connected = 接続済み
status-not-connected = 未接続
window-menu = ウインドウ
minimize-menu = しまう
close-menu = 閉じる
about-text = Retroamp – Retuneのための小さなプレーヤー
ok-button = OK

## Restoring or merging a library, in windows of the system

export-file-name = Retune Library.json
restore-button = 復元
merge-button = 統合
replace-question = ライブラリを置き換えますか？
replace-detail = { $count ->
   *[other] バックアップの{ $count }曲、プレイリスト、設定で現在の内容を置き換えます。この操作は取り消せません。
}
replace-button = 置き換える
cancel-button = キャンセル

## Get Info: a window about one track

info-title = 情報を見る
info-name = 名前
info-artist = アーティスト
info-album = アルバム
info-track = トラック番号
info-genre = ジャンル
info-time = 時間
info-released = リリース日
info-kind = 種類
info-plays = 再生回数
info-last-played = 最後に再生
info-added = 追加日
info-from = 入手元
info-skipped = スキップ
info-file = ファイル
info-spotify-id = Spotify ID
info-in-library = ライブラリ
info-rating = 評価
info-album-rating = アルバムの評価
info-other-genre = { $genre }（Spotifyでは{ $original }）
info-on-disc = ディスク{ $disc }の{ $track }曲目
info-skipped-why = 選んだときだけ再生
info-not-in-library = いいえ。保存すると詳細を表示
info-never = なし
info-unknown-date = 不明
from-file = ローカルファイル
from-saved-track = Spotifyに保存
from-saved-album = 保存したアルバム「{ $album }」
from-retune = Retuneに保持
from-unknown = Spotifyから同期するとすべて表示

## The library window: names of tabs, lists and columns

library-tab = ライブラリ
my-music = マイミュージック
playlists = プレイリスト
view-added = 最近追加した項目
view-played = 最近再生した項目
view-most = よく聴く曲
view-rated = 高評価の曲
view-never = 未再生の曲
column-title = タイトル
column-artist = アーティスト
column-album = アルバム
column-genre = ジャンル
column-year = 年
column-track = No.
column-disc = 枚目
column-time = 時間
column-plays = 再生回数
column-rating = 評価
column-last-played = 最終再生
column-added = 追加日
column-kind = 種類
column-kbps = kbps
column-artists = アーティスト
column-albums = アルバム
column-tracks = 曲
column-release = リリース
column-type = 種類
all-genres = { $count ->
   *[other] すべて（{ $count }ジャンル）
}
all-artists = { $count ->
   *[other] すべて（{ $count }人）
}
all-albums = { $count ->
   *[other] すべて（{ $count }枚）
}
no-genre = ジャンルなし
unknown = 不明
unknown-artist = 不明なアーティスト
unknown-album = 不明なアルバム

## The library window: the buttons at the bottom, about the selected line

play-button = 再生
add-button = + 追加
columns-button = 列
open-button = 開く
open-album-button = アルバムを開く
open-artist-button = アーティストを開く
save-track-button = 保存
remove-track-button = 削除
save-album-button = アルバムを保存
remove-album-button = アルバムを削除
follow-switch = フォロー
following-switch = フォロー中
more-button = もっと見る

## The library window: the panel that chooses lists and columns

lists-heading = リスト
columns-heading = 列
no-room = 金色の列は表示しきれません。クリックで表示します。

## The library window: messages next to the buttons at the bottom

says-connect-to-play = 再生するにはSpotifyに接続してください
says-added-to-queue = { $count ->
   *[other] { $count }曲を「{ now-playing }」に追加しました
}
says-track-saved = 曲を保存しました
says-track-removed = 曲を削除しました
says-album-saved = アルバムを保存しました
says-album-removed = アルバムを削除しました
says-following = { $name }をフォローしました
says-not-following = { $name }のフォローをやめました
says-connect-to-follow = フォローするには左の「{ connect-again }」を選んでください
says-type-first = 先に検索語を入力してください
says-paste-id-first = 先にClient IDを貼り付けてください
says-address-copied = コピーしました。Spotifyのサイトに貼り付けてください。
says-waiting-for-browser = ブラウザでSpotifyを待っています…
says-searching = 検索中…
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

search-button = 検索
search-hint = 上に名前を入力して、{ search-button }をクリックしてください。
searches = 検索履歴
following = フォロー中
connect-again = 再接続
back-button = ◂ 戻る
releases = { $count ->
   *[other] { $count }作品
}
releases-and-mine = { releases }（ライブラリに{ $mine }作品）
type-album = アルバム
type-single = シングル
type-compilation = オムニバス
kind-of-file = { $format }オーディオファイル
saved-mark = 保存済み

## The library window: connecting Spotify, in four steps

connect-heading = Spotifyに接続して始めましょう
connect-step-1 = 1. Spotifyのサイトで自分用の無料アプリを作成します。
connect-step-1-details = { "   " }「Web API」を選択。Redirect URI: { $address }
open-site-button = サイトを開く
copy-address-button = URIをコピー
connect-step-2 = 2. そのClient IDをここに貼り付けます。
paste-button = 貼り付け
connect-step-3 = 3. ブラウザでRetuneを許可して、ここに戻ります。
connect-note = 未接続です。再生にはSpotify Premiumが必要です。
allow-heading = あと1ステップ
allow-why = Retuneが音楽を再生する前に、Spotifyがもう一度確認します。
allow-how = ブラウザで許可して、ここに戻ってください。
allow-button = 再生を許可
later-button = 後で

## What Retune itself reports, about reading the library from Spotify

nothing-to-review = 確認する項目はありません。
review-expired = 確認リストが更新されました。もう一度開いてください。
sync-failed = Spotifyと同期できませんでした。キャッシュ済みのライブラリは変更されていません。ネットワークがSpotifyをブロックしている可能性があります。別のネットワークまたはVPNで、もう一度同期してください。
syncing-tracks = 保存した曲を同期中…
syncing-albums = 保存したアルバムを同期中…
syncing-shows = 保存したポッドキャストを同期中…
syncing-episodes = 保存したエピソードを同期中…
syncing-audiobooks = 保存したオーディオブックを同期中…
saving-library = ライブラリを保存中…
synced-without-genres = ジャンルなしで取り込みました（Spotifyのリクエスト制限）。ジャンルは今後の同期で補われます。
sync-partial = 一部のみ取り込みました。{ $next }
sync-partial-progress = 一部のみ取り込みました（{ $progress }）。{ $next }
partial-goes-on = { $time }以降に自動で完了します。
partial-quota = SpotifyのDevelopment Modeの割り当てを使い切りました。Spotifyがリセットしたら、もう一度同期してください。
partial-later = 完了するには、後で{ file-menu } > { sync-menu }を選んでください。
progress-of = { $done }／{ $total }{ $section ->
    [albums] 枚のアルバム
    [shows] 件のポッドキャスト
    [episodes] エピソード
    [audiobooks] 冊のオーディオブック
   *[tracks] 曲
}
progress-pending = { $section ->
    [albums] アルバムは未処理
    [shows] ポッドキャストは未処理
    [episodes] エピソードは未処理
    [audiobooks] オーディオブックは未処理
   *[tracks] 曲は未処理
}

## What Retune itself reports, about Spotify and playing

client-id-missing = SpotifyのClient IDがありません
connection-changed = Spotifyアカウントが変わりました。再試行してください
sign-in-running = すでにブラウザでSpotifyを待っています
sign-in-port-taken = ポート{ $port }を別のプログラムが使用中です
sign-in-timed-out = ブラウザで応答がありませんでした
sign-in-denied = Spotifyが許可されませんでした
sign-in-failed = Spotifyに接続できませんでした
sign-in-expired = Spotifyからサインアウトしました。再接続してください
account-mismatch = 別のSpotifyアカウントでした。再試行してください
permissions-missing = 新しい権限のためSpotifyに再接続してください
browser-not-opened = ブラウザを開けませんでした
sign-in-inaccessible = Spotifyのサインイン情報を読み書きできません
spotify-unreachable = Spotifyに接続できません
spotify-unavailable = Spotifyで問題が発生しています
spotify-limited = Spotifyから待つよう求められました
spotify-limited-until = Spotifyから{ $time }まで待つよう求められました
quota-used-up = Spotifyの割り当てを使い切りました
quota-used-up-until = { $time }までSpotifyの割り当てがありません
spotify-refused = Spotifyが拒否しました（HTTP { $status }）
change-uncertain = Spotifyで反映されたか確認してください
playback-rejected = 再生にはSpotify Premiumが必要です
playback-reauthorized = 再生が許可されました。再試行してください
built-in-unavailable = 現在Spotifyを再生できません
built-in-restarting = プレーヤーを再起動中…
built-in-stopped = プレーヤーが予期せず停止しました
file-playback-unavailable = 現在ファイルを再生できません
no-spotify-device = 先にSpotifyアプリを開いてください
no-audio-device = 一時停止：使えるオーディオ機器がありません
audiobooks-unsupported = オーディオブックはまだ再生できません
track-unavailable = 利用不可：{ $name }
nothing-playing = 何も再生していません
no-track-chosen = 再生する曲を選んでください
nothing-to-play = 再生するものがありません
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
volume-not-applied = 音量は保存済み、未反映：{ $cause }
repeat-not-applied = リピートは保存済み、未反映：{ $cause }
playback-not-resumed = 再生を続けられません：{ $cause }

## What Retune itself reports, about the library

change-not-saved = 変更を保存できませんでした
recovery-required = Retroampを再起動してライブラリを修復してください
library-busy = ライブラリを処理中です。少し後で再試行してください
track-not-in-library = この曲はもうライブラリにありません
import-running = すでにファイルを追加中です
files-not-added = { $count ->
   *[other] { $count }件のファイルを追加できませんでした（{ $file }など）
}
sync-before-removing = 先にSpotifyから同期してください

## What Retune itself reports, about Last.fm, files and starting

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

backup-retune = Retune をバックアップ…
restore-retune = Retune を復元…
backup-saved = 音声ファイルと認証情報を除いてバックアップを検証し、保存しました。
restore-detail = { $date } · { $count } 曲{ $account }。インポート作業を含む全データを置き換えますか？Retroamp は終了します。再度開くと復元が完了します。データフォルダに控えを保存します。
backup-label = Retune バックアップ

relink-folder = 音楽フォルダを再リンク…
relink-detail = 一致 { $matched }、不明 { $missing }、競合 { $conflicts }。一致した参照のみ変更します。ファイルは移動もコピーもしません。
relink-done = { $count } 曲を再リンクしました。
relink-action = 再リンク

relink-question = 一部の音楽ファイルが見つかりません。今すぐ音楽フォルダを指定しますか？
