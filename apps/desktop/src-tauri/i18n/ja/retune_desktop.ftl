# The menus, dialogs and window titles. PLATFORM() is "macos", "windows" or "linux".
# "&" stands before the letter that opens an item on Windows and Linux.

## Menu: the app itself

menu-preferences = 環境設定…
menu-hide = Retuneを隠す
menu-hide-others = ほかを隠す
menu-show-all = すべてを表示
menu-quit =
    { PLATFORM() ->
        [macos] Retuneを終了
       *[other] 終了(&X)
    }

## Menu: File

menu-file = ファイル
menu-setup-library = ライブラリを設定…
menu-get-info = 情報を見る
# The window names this item too: messages.ts.
menu-sync = Spotifyから同期
menu-lastfm-importer = Last.fmから取り込む…
menu-add-files = ローカルファイルを追加…
menu-add-folder = ローカルフォルダを追加…
menu-export = ライブラリを書き出す…
menu-restore = ライブラリを復元…
menu-merge = ライブラリを統合…

## Menu: Edit

menu-edit = 編集
menu-undo = 取り消す
menu-redo = やり直す
menu-cut =
    { PLATFORM() ->
        [macos] カット
       *[other] 切り取り(&T)
    }
menu-copy =
    { PLATFORM() ->
        [macos] コピー
       *[other] コピー(&C)
    }
menu-paste =
    { PLATFORM() ->
        [macos] ペースト
       *[other] 貼り付け(&P)
    }
menu-select-all =
    { PLATFORM() ->
        [macos] すべてを選択
       *[other] すべて選択(&A)
    }

## Menu: View

menu-view = 表示
menu-zoom-in = 拡大
menu-zoom-out = 縮小
menu-actual-size = 実際のサイズ
menu-theme = テーマ
menu-theme-system = システム
menu-theme-light = ライト
menu-theme-dark = ダーク
menu-browser = カラムブラウザを表示／非表示
menu-zebra = 行を交互に色分け
menu-player = プレーヤー

## Menu: Controls

menu-controls = コントロール
menu-play-pause = 再生／一時停止
# The key that does the same.
key-space = スペース
menu-previous = 前の曲
menu-next = 次の曲

## Menu: Account

menu-account = アカウント
menu-connect = Spotifyに接続…
menu-disconnect = 接続を解除
account-connected = 接続済み
account-permissions = 接続済み、新しい権限が必要です
account-disconnected = 未接続

## Menu: Window

menu-window = ウインドウ
menu-minimize =
    { PLATFORM() ->
        [macos] しまう
       *[other] 最小化(&M)
    }
menu-maximize =
    { PLATFORM() ->
        [macos] 拡大／縮小
       *[other] 最大化(&X)
    }
menu-close-window =
    { PLATFORM() ->
        [macos] ウインドウを閉じる
        [windows] 閉じる
       *[other] ウインドウを閉じる(&L)
    }

## Menu: Help

menu-help = ヘルプ
menu-about = Retuneについて
about-text =
    Retune { $version }

    自分で編集した情報はこのコンピュータにだけ保存されます

## Dialogs that choose files

files-audio = オーディオファイル
files-library = Retuneライブラリ
file-name-library = Retune Library

## Before a backup replaces the library

replace-question = ライブラリを置き換えますか？この操作は取り消せません。
replace-yes = 置き換える
replace-no = キャンセル

## Window titles

title-preferences = 環境設定
title-importer = Last.fmから取り込む

## The importer window, when another player opened it

player-busy = プレーヤーが応答しません。
player-gone = プレーヤーが終了しました。
player-permission = 先にプレーヤーのウインドウでSpotifyでの再生を許可してください。

backup-retune = Retune をバックアップ…
restore-retune = Retune を復元…
backup-saved = 音声ファイルと認証情報を除いてバックアップを検証し、保存しました。
restore-detail = { $date } · { $count } 曲{ $account }。インポート作業を含む全データを置き換えますか？Retune は終了します。再度開くと復元が完了します。データフォルダに控えを保存します。
backup-label = Retune バックアップ

relink-folder = 音楽フォルダを再リンク…
relink-detail = 一致 { $matched }、不明 { $missing }、競合 { $conflicts }。一致した参照のみ変更します。ファイルは移動もコピーもしません。
relink-done = { $count } 曲を再リンクしました。
relink-action = 再リンク

relink-question = 一部の音楽ファイルが見つかりません。今すぐ音楽フォルダを指定しますか？
