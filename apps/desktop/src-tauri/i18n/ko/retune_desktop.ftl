# The menus, dialogs and window titles. PLATFORM() is "macos", "windows" or "linux".
# "&" stands before the letter that opens an item on Windows and Linux.

## Menu: the app itself

menu-preferences = 환경설정…
menu-hide = Retune 가리기
menu-hide-others = 기타 가리기
menu-show-all = 모두 보기
menu-quit =
    { PLATFORM() ->
        [macos] Retune 종료
       *[other] 끝내기(&X)
    }

## Menu: File

menu-file = 파일
menu-setup-library = 보관함 설정…
menu-get-info = 정보 가져오기
# The window names this item too: messages.ts.
menu-sync = Spotify에서 동기화
menu-lastfm-importer = Last.fm에서 가져오기…
menu-add-files = 로컬 파일 추가…
menu-add-folder = 로컬 폴더 추가…
menu-export = 보관함 내보내기…
menu-restore = 보관함 복원…
menu-merge = 보관함 병합…

## Menu: Edit

menu-edit = 편집
menu-undo = 실행 취소
menu-redo = 실행 복귀
menu-cut =
    { PLATFORM() ->
        [macos] 오려두기
       *[other] 잘라내기(&T)
    }
menu-copy =
    { PLATFORM() ->
        [macos] 복사하기
       *[other] 복사(&C)
    }
menu-paste =
    { PLATFORM() ->
        [macos] 붙여넣기
       *[other] 붙여넣기(&P)
    }
menu-select-all =
    { PLATFORM() ->
        [macos] 전체 선택
       *[other] 모두 선택(&A)
    }

## Menu: View

menu-view = 보기
menu-zoom-in = 확대
menu-zoom-out = 축소
menu-actual-size = 실제 크기
menu-theme = 테마
menu-theme-system = 시스템
menu-theme-light = 밝게
menu-theme-dark = 어둡게
menu-browser = 열 브라우저 보기/가리기
menu-zebra = 줄무늬 행
menu-player = 플레이어

## Menu: Controls

menu-controls = 제어
menu-play-pause = 재생/일시 정지
# The key that does the same.
key-space = 스페이스
menu-previous = 이전 노래
menu-next = 다음 노래

## Menu: Account

menu-account = 계정
menu-connect = Spotify에 연결…
menu-disconnect = 연결 해제
account-connected = 연결됨
account-permissions = 연결됨, 새 권한 필요
account-disconnected = 연결 안 됨

## Menu: Window

menu-window = 윈도우
menu-minimize =
    { PLATFORM() ->
        [macos] 최소화
       *[other] 최소화(&M)
    }
menu-maximize =
    { PLATFORM() ->
        [macos] 확대/축소
       *[other] 최대화(&X)
    }
menu-close-window =
    { PLATFORM() ->
        [macos] 윈도우 닫기
        [windows] 닫기
       *[other] 창 닫기(&L)
    }

## Menu: Help

menu-help = 도움말
menu-about = Retune에 관하여
about-text =
    Retune { $version }

    직접 편집한 정보는 이 컴퓨터에만 남아요

## Dialogs that choose files

files-audio = 오디오 파일
files-library = Retune 보관함
file-name-library = Retune Library

## Before a backup replaces the library

replace-question = 보관함을 대체할까요? 이 작업은 되돌릴 수 없어요.
replace-yes = 대체
replace-no = 취소

## Window titles

title-preferences = 환경설정
title-importer = Last.fm에서 가져오기

## The importer window, when another player opened it

player-busy = 플레이어가 응답하지 않아요.
player-gone = 플레이어가 종료됐어요.
player-permission = 먼저 플레이어 창에서 Spotify 재생을 허용하세요.

backup-retune = Retune 백업…
restore-retune = Retune 복원…
backup-saved = 오디오 파일과 로그인 정보를 제외한 백업을 확인하고 저장했습니다.
restore-detail = { $date } · { $count }곡{ $account }. 가져오기 작업을 포함한 모든 데이터를 교체할까요? Retune을 종료합니다. 다시 열어 복원을 완료하세요. 데이터 폴더에 사본이 저장됩니다.
backup-label = Retune 백업

relink-folder = 음악 폴더 다시 연결…
relink-detail = 일치 { $matched }, 누락 { $missing }, 충돌 { $conflicts }. 일치하는 참조만 변경합니다. 파일을 이동하거나 복사하지 않습니다.
relink-done = { $count }곡을 다시 연결했습니다.
relink-action = 다시 연결

relink-question = 일부 음악 파일을 찾을 수 없습니다. 지금 음악 폴더를 선택할까요?
