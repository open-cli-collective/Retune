### Korean. What each text is for, and how long it can be, is in ../en/retroamp.ftl.

## Now and then, in several windows

connect-button = 연결
disconnect-button = 연결 해제
loading = 불러오는 중…
tracks = { $count ->
   *[other] { $count }곡
}
tracks-and-length = { tracks }, { $length }
hours-and-minutes = { $hours }시간 { $minutes }분
list-comma = { ", " }
playlist-not-shared = Spotify가 이 플레이리스트의 노래를 공유하지 않아요
today = 오늘
yesterday = 어제

## The player: the small main window

suggest-connecting = Spotify를 연결해서 시작하세요
suggest-finding = ML을 눌러 음악을 찾으세요
suggest-playing = 재생 버튼을 누르세요
seek-to = 이동: { $time } / { $length }
volume-percent = 음량: { $percent }%
volume-short = VOL { $percent }
playing-local = 로컬
bitrate = { $rate }kbps
shuffle-switch = 셔플
repeat-switch = 반복
repeat-one-switch = 1곡 반복
add-files-button = 추가

## Messages that scroll through the display of the player for a few seconds

says-allow-playing = 재생하려면 Spotify 허용이 한 번 더 필요해요
says-adding = 음악 추가 중…
says-added = { $count ->
   *[other] { $count }곡 추가됨
}
says-connect-spotify-first = 먼저 Spotify를 연결하세요
says-continue-in-browser = 브라우저에서 계속하세요
says-spotify-connected = Spotify 연결됨
says-spotify-disconnected = Spotify 연결 해제됨
says-opening-importer = Last.fm 가져오기 여는 중…
says-importer-open = Last.fm 가져오기가 열려 있어요
says-syncing = Spotify와 동기화 중…
says-syncing-already = 이미 Spotify와 동기화 중이에요
says-sync-waits = Spotify가 잠시 기다리래요. 동기화는 나중에 이어져요
says-synced = Spotify 보관함 동기화됨
says-exported = 보관함 내보냄: { $file }
says-restored = { $count ->
   *[other] 보관함 복원됨: { $count }곡
}
says-merged = { $count ->
   *[other] { $count }곡짜리 보관함 병합됨
}
says-select-first = 먼저 노래를 선택하세요

## The playlist, below the player

now-playing = 지금 재생 중
all-music = 모든 음악
choose-a-list = 목록 선택

## Last.fm, a strip below the player

lastfm-loading = Last.fm: 불러오는 중…
lastfm-allow = Last.fm: 브라우저에서 Retune을 허용하세요
lastfm-signed-out = Last.fm: 로그아웃됨, 다시 연결하세요
lastfm-not-available = Last.fm: 사용할 수 없음
lastfm-not-connected = Last.fm: 연결 안 됨
lastfm-scrobbling = Last.fm: { $name } 계정으로 스크로블 중
lastfm-connected = Last.fm: { $name } 계정 연결됨, 스크로블 꺼짐
scrobble-switch = 스크로블
says-lastfm-connected = Last.fm 연결됨
says-connect-lastfm-first = 먼저 Last.fm을 연결하세요

## The preferences

preferences-title = 환경설정
audio-heading = 오디오
library-heading = 보관함
quality-label = 음질
play-with-label = 재생 방식
volume-label = 음량
albums-label = 앨범
counts-label = 재생 인정 기준
cache-label = 오디오 캐시
sorting-label = 정렬
account-label = 계정
language-label = 언어
quality-normal = 보통
quality-high = 높음
quality-very-high = 매우 높음
play-with-spotify = SPOTIFY 앱
same-volume = 모든 노래를 같은 음량으로
no-gaps = 노래 사이 공백 없애기
percent-played = { $percent }%
at-the-end = 끝까지 재생
ignore-the = 맨 앞의 “THE” 무시
add-all-of-spotify = 내 SPOTIFY 보관함 전체 추가
connect-at-start = RETROAMP 시작 시 연결
system-language = 시스템
cache-size = { $size }GB
cache-used = { $used }/{ $limit }GB 사용
less-than-a-bit = 0.1 미만
cache-empty = 비어 있음
cache-clearing = 지우는 중…
clear-all = 모두 지우기
clear-others = 다른 음질 지우기
account-connected = 연결됨
account-not-connected = 연결 안 됨
account-needs-permissions = 새 권한 필요
saved-right-away = 모든 변경 사항은 바로 저장돼요.
spotify-app-plays = Spotify 앱이 재생 중이라 음질, 공백, 캐시 설정은 적용되지 않아요.

## The menus at the top of the screen, as macOS words them

about-menu = Retroamp에 관하여
preferences-menu = 환경설정…
hide-menu = Retroamp 가리기
hide-others-menu = 기타 가리기
show-all-menu = 모두 보기
quit-menu = Retroamp 종료
file-menu = 파일
info-menu = 정보 가져오기
sync-menu = Spotify에서 동기화
importer-menu = Last.fm에서 가져오기…
add-files-menu = 로컬 파일 또는 폴더 추가…
export-menu = 보관함 내보내기…
restore-menu = 보관함 복원…
merge-menu = 보관함 병합…
edit-menu = 편집
cut-menu = 오려두기
copy-menu = 복사하기
paste-menu = 붙여넣기
select-all-menu = 전체 선택
view-menu = 보기
player-menu = 플레이어
controls-menu = 제어
play-pause-menu = 재생/일시 정지
previous-menu = 이전
next-menu = 다음
account-menu = 계정
connect-menu = Spotify에 연결…
disconnect-menu = Spotify 연결 해제
status-looking = 계정 확인 중…
status-permissions = 연결됨, 새 권한 필요
status-connected = 연결됨
status-not-connected = 연결 안 됨
window-menu = 윈도우
minimize-menu = 최소화
close-menu = 닫기
about-text = Retroamp – Retune을 위한 작은 플레이어
ok-button = 확인

## Restoring or merging a library, in windows of the system

export-file-name = Retune Library.json
restore-button = 복원
merge-button = 병합
replace-question = 보관함을 대체할까요?
replace-detail = { $count ->
   *[other] 백업의 노래 { $count }곡, 플레이리스트, 설정으로 현재 내용을 대체해요. 이 작업은 되돌릴 수 없어요.
}
replace-button = 대체
cancel-button = 취소

## Get Info: a window about one track

info-title = 정보 가져오기
info-name = 이름
info-artist = 아티스트
info-album = 앨범
info-track = 트랙 번호
info-genre = 장르
info-time = 시간
info-released = 발매일
info-kind = 종류
info-plays = 재생 횟수
info-last-played = 마지막 재생
info-added = 추가일
info-from = 출처
info-skipped = 건너뜀
info-file = 파일
info-spotify-id = Spotify ID
info-in-library = 보관함
info-rating = 별점
info-album-rating = 앨범 별점
info-other-genre = { $genre }(Spotify: { $original })
info-on-disc = 디스크 { $disc }의 { $track }번
info-skipped-why = 직접 골랐을 때만 재생
info-not-in-library = 아니요. 저장하면 더 볼 수 있어요
info-never = 없음
info-unknown-date = 알 수 없음
from-file = 로컬 파일
from-saved-track = Spotify에 저장됨
from-saved-album = 저장한 앨범 “{ $album }”
from-retune = Retune에 보관됨
from-unknown = Spotify에서 동기화하면 모두 보여요

## The library window: names of tabs, lists and columns

library-tab = 보관함
my-music = 내 음악
playlists = 플레이리스트
view-added = 최근 추가된 항목
view-played = 최근 재생한 항목
view-most = 많이 재생한 노래
view-rated = 별점 높은 노래
view-never = 재생한 적 없는 노래
column-title = 제목
column-artist = 아티스트
column-album = 앨범
column-genre = 장르
column-year = 연도
column-track = 트랙
column-disc = 디스크
column-time = 시간
column-plays = 재생 수
column-rating = 별점
column-last-played = 마지막 재생
column-added = 추가일
column-kind = 종류
column-kbps = KBPS
column-artists = 아티스트
column-albums = 앨범
column-tracks = 노래
column-release = 발매작
column-type = 종류
all-genres = { $count ->
   *[other] 전체({ $count }개 장르)
}
all-artists = { $count ->
   *[other] 전체(아티스트 { $count }명)
}
all-albums = { $count ->
   *[other] 전체(앨범 { $count }개)
}
no-genre = 장르 없음
unknown = 알 수 없음
unknown-artist = 알 수 없는 아티스트
unknown-album = 알 수 없는 앨범

## The library window: the buttons at the bottom, about the selected line

play-button = 재생
add-button = + 추가
columns-button = 열
open-button = 열기
open-album-button = 앨범 열기
open-artist-button = 아티스트 열기
save-track-button = 저장
remove-track-button = 제거
save-album-button = 앨범 저장
remove-album-button = 앨범 제거
follow-switch = 팔로우
following-switch = 팔로잉
more-button = 더 보기

## The library window: the panel that chooses lists and columns

lists-heading = 목록
columns-heading = 열
no-room = 금색 열은 자리가 없어 숨겨졌어요. 클릭하면 보여요.

## The library window: messages next to the buttons at the bottom

says-connect-to-play = 재생하려면 Spotify를 연결하세요
says-added-to-queue = { $count ->
   *[other] “{ now-playing }”에 { $count }곡 추가됨
}
says-track-saved = 노래 저장됨
says-track-removed = 노래 제거됨
says-album-saved = 앨범 저장됨
says-album-removed = 앨범 제거됨
says-following = { $name } 팔로우 시작
says-not-following = { $name } 팔로우 취소됨
says-connect-to-follow = 팔로우하려면 왼쪽에서 ‘{ connect-again }’을 고르세요
says-type-first = 먼저 검색어를 입력하세요
says-paste-id-first = 먼저 Client ID를 붙여넣으세요
says-address-copied = 복사됨. Spotify 사이트에 붙여넣으세요.
says-waiting-for-browser = 브라우저에서 Spotify를 기다리는 중…
says-searching = 검색 중…
some-artists = { $shown }/{ $count ->
   *[other] 아티스트 { $count }명
}
some-albums = { $shown }/{ $count ->
   *[other] 앨범 { $count }개
}
some-tracks = { $shown }/{ $count ->
   *[other] { $count }곡
}
some-releases = { $shown }/{ $count }

## The library window: the Spotify tab

search-button = 검색
search-hint = 위에 이름을 입력하고 { search-button } 버튼을 누르세요.
searches = 검색 기록
following = 팔로잉
connect-again = 다시 연결
back-button = ◂ 뒤로
releases = { $count ->
   *[other] 발매작 { $count }개
}
releases-and-mine = { releases }, 내 보관함에 { $mine }개
type-album = 앨범
type-single = 싱글
type-compilation = 컴필레이션
kind-of-file = { $format } 오디오 파일
saved-mark = 저장됨

## The library window: connecting Spotify, in four steps

connect-heading = Spotify를 연결해서 시작하세요
connect-step-1 = 1. Spotify 사이트에서 나만의 무료 앱을 만드세요.
connect-step-1-details = { "   " }“Web API” 선택. Redirect URI: { $address }
open-site-button = 사이트 열기
copy-address-button = URI 복사
connect-step-2 = 2. 그 앱의 Client ID를 여기에 붙여넣으세요.
paste-button = 붙여넣기
connect-step-3 = 3. 브라우저에서 Retune을 허용한 후 돌아오세요.
connect-note = 연결 안 됨. 재생하려면 Spotify Premium이 필요해요.
allow-heading = 한 단계만 더
allow-why = Retune이 음악을 재생하기 전에 Spotify가 한 번 더 물어봐요.
allow-how = 브라우저에서 허용한 후 돌아오세요.
allow-button = 재생 허용
later-button = 나중에

## What Retune itself reports, about reading the library from Spotify

nothing-to-review = 확인할 항목이 없어요.
review-expired = 확인 목록이 그사이에 바뀌었어요. 다시 열어 주세요.
sync-failed = Spotify와 동기화하지 못했어요. 캐시된 보관함은 바뀌지 않았어요. 네트워크가 Spotify를 막고 있을 수 있어요. 다른 네트워크나 VPN으로 다시 동기화해 주세요.
syncing-tracks = 저장한 노래 동기화 중…
syncing-albums = 저장한 앨범 동기화 중…
syncing-shows = 저장한 팟캐스트 동기화 중…
syncing-episodes = 저장한 에피소드 동기화 중…
syncing-audiobooks = 저장한 오디오북 동기화 중…
saving-library = 보관함 저장 중…
synced-without-genres = 장르 없이 가져왔어요(Spotify 요청 제한). 장르는 다음 동기화 때 채워져요.
sync-partial = 일부만 가져왔어요. { $next }
sync-partial-progress = 일부만 가져왔어요({ $progress }). { $next }
partial-goes-on = { $time } 이후 자동으로 마무리돼요.
partial-quota = Spotify Development Mode 할당량을 다 썼어요. Spotify가 초기화하면 다시 동기화하세요.
partial-later = 마무리하려면 나중에 { file-menu } > { sync-menu }를 선택하세요.
progress-of = { $section ->
    [albums] 앨범
    [shows] 팟캐스트
    [episodes] 에피소드
    [audiobooks] 오디오북
   *[tracks] 노래
} { $done }/{ $total }
progress-pending = { $section ->
    [albums] 앨범
    [shows] 팟캐스트
    [episodes] 에피소드
    [audiobooks] 오디오북
   *[tracks] 노래
} 대기 중

## What Retune itself reports, about Spotify and playing

client-id-missing = Spotify Client ID가 없어요
connection-changed = Spotify 계정이 바뀌었어요. 다시 시도하세요
sign-in-running = 이미 브라우저에서 Spotify를 기다리는 중
sign-in-port-taken = 다른 프로그램이 포트 { $port } 사용 중
sign-in-timed-out = 브라우저에서 응답이 없었어요
sign-in-denied = Spotify가 허용되지 않았어요
sign-in-failed = Spotify에 연결하지 못했어요
sign-in-expired = Spotify 로그아웃됨. 다시 연결하세요
account-mismatch = 다른 Spotify 계정이었어요. 다시 시도하세요
permissions-missing = 새 권한을 위해 Spotify를 다시 연결하세요
browser-not-opened = 브라우저가 열리지 않았어요
sign-in-inaccessible = Spotify 로그인 정보를 읽거나 저장할 수 없어요
spotify-unreachable = Spotify에 연결할 수 없어요
spotify-unavailable = Spotify에 문제가 있어요. 나중에 다시 시도하세요
spotify-limited = Spotify가 잠시 기다리래요
spotify-limited-until = Spotify가 { $time }까지 기다리래요
quota-used-up = Spotify 할당량을 다 썼어요
quota-used-up-until = { $time }까지 Spotify 할당량 소진
spotify-refused = Spotify가 거부했어요(HTTP { $status })
change-uncertain = Spotify에서 반영됐는지 확인하세요
playback-rejected = 재생하려면 Spotify Premium이 필요해요
playback-reauthorized = 재생이 다시 허용됐어요. 다시 시도하세요
built-in-unavailable = 지금은 Spotify를 재생할 수 없어요
built-in-restarting = 플레이어 다시 시작 중…
built-in-stopped = 플레이어가 예기치 않게 멈췄어요
file-playback-unavailable = 지금은 파일을 재생할 수 없어요
no-spotify-device = 먼저 Spotify 앱을 여세요
no-audio-device = 일시 정지: 쓸 수 있는 오디오 기기 없음
audiobooks-unsupported = 오디오북은 아직 재생할 수 없어요
track-unavailable = 사용할 수 없음: { $name }
nothing-playing = 재생 중인 항목 없음
no-track-chosen = 재생할 노래를 고르세요
nothing-to-play = 재생할 항목이 없어요
no-enabled-track = 이 노래들은 모두 건너뛰어요
file-not-in-library = 이 파일은 보관함에 없어요
queue-changed = “{ now-playing }”이 바뀌었어요. 다시 시도하세요
playlist-changed = 플레이리스트가 바뀌었어요. 다시 시도하세요
library-changed = 보관함이 바뀌었어요. 다시 시도하세요
playlist-not-found = 이 플레이리스트는 이제 없어요
playback-replaced = 지금은 다른 항목이 재생 중이에요
playback-stopped = 재생이 멈췄어요
spotify-was-disconnected = Spotify 연결이 해제됐어요
playback-not-started = 재생이 시작되지 않았어요
volume-not-applied = 음량 저장됨, 적용 안 됨: { $cause }
repeat-not-applied = 반복 저장됨, 적용 안 됨: { $cause }
playback-not-resumed = 계속 재생할 수 없어요: { $cause }

## What Retune itself reports, about the library

change-not-saved = 변경 사항을 저장하지 못했어요
recovery-required = Retroamp를 다시 시작해서 보관함을 복구하세요
library-busy = 보관함 처리 중이에요. 잠시 후 다시 시도하세요
track-not-in-library = 이 노래는 이제 보관함에 없어요
import-running = 이미 파일을 추가하는 중이에요
files-not-added = { $count ->
   *[other] { $file } 등 파일 { $count }개를 추가하지 못했어요
}
sync-before-removing = 먼저 Spotify에서 동기화하세요

## What Retune itself reports, about Last.fm, files and starting

lastfm-storage-failed = Last.fm 꺼짐: Retroamp 재시작
lastfm-rejected = Last.fm이 이 Retroamp를 거부
lastfm-unreachable = Last.fm에 문제가 있어요
lastfm-refused = Last.fm이 거부했어요
lastfm-sign-in-expired = Last.fm 대기 시간 초과. 재연결
lastfm-sign-in-replaced = Last.fm 로그인 취소됨
lastfm-sign-in-failed = Last.fm에 연결하지 못함
importer-not-responding = 먼저 가져오기 창을 닫으세요
importer-not-opened = 가져오기 창이 안 열려요
program-not-installed = 설치 안 됨: { $program }
program-not-started = 시작할 수 없음: { $program }
player-already-opening = 다른 플레이어가 열리는 중
folder-in-use = 다른 Retune이 사용 중: { $folder }
data-not-loaded = Retune 데이터를 못 읽음
library-damaged = 보관함이 손상되어 비었어요. 이전 파일: { $file }
spotify-sign-in-damaged = Spotify 로그인 손상. 재연결
spotify-library-not-loaded = Spotify 음악을 못 불러옴
backup-not-written = 백업을 저장하지 못함
backup-not-read = 백업을 읽지 못함
backup-invalid = 백업이 아니거나 손상됨
backup-unsupported = 다른 버전의 백업이에요
cache-not-cleared = 캐시를 지우지 못함

backup-retune = Retune 백업…
restore-retune = Retune 복원…
backup-saved = 오디오 파일과 로그인 정보를 제외한 백업을 확인하고 저장했습니다.
restore-detail = { $date } · { $count }곡{ $account }. 가져오기 작업을 포함한 모든 데이터를 교체할까요? Retroamp을 종료합니다. 다시 열어 복원을 완료하세요. 데이터 폴더에 사본이 저장됩니다.
backup-label = Retune 백업

relink-folder = 음악 폴더 다시 연결…
relink-detail = 일치 { $matched }, 누락 { $missing }, 충돌 { $conflicts }. 일치하는 참조만 변경합니다. 파일을 이동하거나 복사하지 않습니다.
relink-done = { $count }곡을 다시 연결했습니다.
relink-action = 다시 연결

relink-question = 일부 음악 파일을 찾을 수 없습니다. 지금 음악 폴더를 선택할까요?
