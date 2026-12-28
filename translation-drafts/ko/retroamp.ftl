### Everything that Retroamp says, in English. The other languages translate this.
###
### The comment above a text says where it is, for whoever translates it. "Max 9"
### is the number of letters that its place has room for, whatever the language,
### without those of the values in it. A test checks them. Without one the place grows, or the end is cut off with
### an ellipsis.

## Now and then, in several windows

# Button that starts to connect an account, or connects it again.
# Max 22
connect-button = 연결
# Button that disconnects the account.
disconnect-button = 연결 해제
# In place of a list or number that is still being read.
loading = 불러오는 중…
# How many tracks a list has.
# Max 14
tracks = { $count ->
   *[other] { $count }곡
}
# At the end of a list: how many tracks, and how long they play, such as "7 tracks, 35:50".
tracks-and-length = { tracks }, { $length }
# How long a list plays when it is more than an hour, such as "2h 05m". Minutes always have two digits.
hours-and-minutes = { $hours }시간 { $minutes }분
# A list or column of the user's own playlists cannot be opened, because Spotify keeps its tracks to itself.
playlist-not-shared = Spotify가 이 플레이리스트의 노래를 공유하지 않아요
# In the column of when a track was played or added.
# Max 14
today = 오늘
# Max 14
yesterday = 어제

## The player: the small main window

# In the display of the empty player, which has no music at all and no Spotify account.
# Max 33
suggest-connecting = Spotify를 연결해서 시작하세요
# In the display of the empty player: "ML" is what is written on the button that opens the library. Keep ML.
# Max 33
suggest-finding = ML을 눌러 음악을 찾으세요
# In the display of the player while nothing plays.
# Max 33
suggest-playing = 재생 버튼을 누르세요
# In the display while someone drags the position in the track, such as "Seek to 1:05 / 3:20".
seek-to = 이동: { $time } / { $length }
# In the display while someone drags the volume.
volume-percent = 음량: { $percent }%
# Below the display, with the volume from 0 to 100.
# Max 8
volume-short = VOL { $percent }
# Below the display: what plays is a file on this computer. The same place says SPOTIFY for the others.
# Max 10
playing-local = 로컬
# Below the display: how good the sound of the track is, in kilobits per second.
# Max 11
bitrate = { $rate }kbps
# Switch with a light that plays the tracks in random order.
# Max 9
shuffle-switch = 셔플
# Switch with a light that plays all tracks again and again.
# Max 8
repeat-switch = 반복
# The same switch, when it repeats only the one track. "REP" is short for REPEAT.
# Max 8
repeat-one-switch = 1곡 반복
# Button of the system's window that chooses files and folders to add to the library.
add-files-button = 추가

## Messages that scroll through the display of the player for a few seconds

# Spotify wants another permission before Retroamp may play. The library opens and shows how.
says-allow-playing = 재생하려면 Spotify 허용이 한 번 더 필요해요
says-adding = 음악 추가 중…
says-added = { $count ->
   *[other] { $count }곡 추가됨
}
# After someone wants something that needs a Spotify account.
says-connect-spotify-first = 먼저 Spotify를 연결하세요
# Spotify's page is open in the web browser, and the user goes on there.
says-continue-in-browser = 브라우저에서 계속하세요
says-spotify-connected = Spotify 연결됨
says-spotify-disconnected = Spotify 연결 해제됨
# The importer is a window of its own that takes over what was played from Last.fm.
says-opening-importer = Last.fm 가져오기 여는 중…
says-importer-open = Last.fm 가져오기가 열려 있어요
# Sync: reading the user's library from Spotify.
says-syncing = Spotify와 동기화 중…
says-syncing-already = 이미 Spotify와 동기화 중이에요
# Spotify allows only so many questions in a time.
says-sync-waits = Spotify가 잠시 기다리래요. 동기화는 나중에 이어져요
says-synced = Spotify 보관함 동기화됨
# { $file } is the name of the file.
says-exported = 보관함 내보냄: { $file }
# All music and settings now are those of a backup.
says-restored = { $count ->
   *[other] 보관함 복원됨: { $count }곡
}
# The music of a backup was added to the library.
says-merged = { $count ->
   *[other] { $count }곡짜리 보관함 병합됨
}
# Someone asks for information while no track is selected.
says-select-first = 먼저 노래를 선택하세요

## The playlist, below the player

# Name of the list of what is playing, on the button that chooses another list.
# Max 33
now-playing = 지금 재생 중
# Name of the list of the whole library. It is also the first of the views in the library window.
# Max 22
all-music = 모든 음악
# Next to that button while the lists to choose from are shown.
# Max 30
choose-a-list = 목록 선택

## Last.fm, a strip below the player. Scrobbling is what Last.fm calls noting what someone plays

# The line about the account. All of them start with "Last.fm:".
# Max 64
lastfm-loading = Last.fm: 불러오는 중…
# The user has to agree on the page of Last.fm that is open in the browser.
# Max 64
lastfm-allow = Last.fm: 브라우저에서 Retune을 허용하세요
# Max 64
lastfm-signed-out = Last.fm: 로그아웃됨, 다시 연결하세요
# This copy of the program cannot use Last.fm.
# Max 64
lastfm-not-available = Last.fm: 사용할 수 없음
# Max 64
lastfm-not-connected = Last.fm: 연결 안 됨
# { $name } is the name of the account, with at most 15 letters.
# Max 49
lastfm-scrobbling = Last.fm: { $name } 계정으로 스크로블 중
# Max 49
lastfm-connected = Last.fm: { $name } 계정 연결됨, 스크로블 꺼짐
# Switch with a light: whether what plays is noted at Last.fm.
scrobble-switch = 스크로블
# Messages in the display of the player.
says-lastfm-connected = Last.fm 연결됨
says-connect-lastfm-first = 먼저 Last.fm을 연결하세요

## The preferences

# Name of the window, in its title bar.
# Max 40
preferences-title = 환경설정
# Headings of the two parts.
# Max 30
audio-heading = 오디오
# Max 30
library-heading = 보관함
# Names in front of the switches. Quality is that of the sound from Spotify.
# Max 17
quality-label = 음질
# Which program plays the music of Spotify: Retroamp or Spotify's own app.
# Max 17
play-with-label = 재생 방식
# Max 17
volume-label = 음량
# In front of the switch NO GAPS BETWEEN TRACKS.
# Max 17
albums-label = 앨범
# In front of how much of a track has to be played to count: 50%, 75%, 90% or AT THE END.
# Max 17
counts-label = 재생 인정 기준
# In front of how large the store for music from Spotify may be, such as 5 GB.
# Max 17
cache-label = 오디오 캐시
# Max 17
sorting-label = 정렬
# Max 17
account-label = 계정
# In front of the menu that chooses the language.
# Max 17
language-label = 언어
# Switches for the quality. All three are in one line, with at most 45 letters together.
quality-normal = 보통
quality-high = 높음
quality-very-high = 매우 높음
# Switch: Spotify's own app plays the music. The other choice is RETROAMP.
play-with-spotify = SPOTIFY 앱
# Switch: loud and quiet tracks play equally loud.
# Max 53
same-volume = 모든 노래를 같은 음량으로
# Switch: the next track starts without a pause.
# Max 53
no-gaps = 노래 사이 공백 없애기
# Switches: a track counts as played after that much of it.
# Max 4
percent-played = { $percent }%
# Switch: a track counts as played only when it has ended.
# Max 25
at-the-end = 끝까지 재생
# Switch: The Beatles are sorted under B. The English article is meant, so keep "THE".
# Max 53
ignore-the = 맨 앞의 “THE” 무시
# Switch: everything that is saved in Spotify gets into the library by itself.
# Max 53
add-all-of-spotify = 내 SPOTIFY 보관함 전체 추가
# Switch: connects to Spotify by itself.
# Max 53
connect-at-start = RETROAMP 시작 시 연결
# First line in the menu of languages: that of the computer. The others are ENGLISH, DEUTSCH and so on.
# Max 20
system-language = 시스템
# Switches for how large the store for music may be.
# Max 8
cache-size = { $size }GB
# How full the store for music is. It is in one line with both buttons after it, with at most 41 letters together, without the numbers.
cache-used = { $used }/{ $limit }GB 사용
# For { $used }, when it is less than that. Write the number as the language does, such as 0,1.
less-than-a-bit = 0.1 미만
cache-empty = 비어 있음
cache-clearing = 지우는 중…
# Buttons that delete the stored music: all of it, or what was stored in another quality than the one that is chosen now.
clear-all = 모두 지우기
clear-others = 다른 음질 지우기
# The Spotify account, in front of the button CONNECT or DISCONNECT.
# Max 24
account-connected = 연결됨
# Max 24
account-not-connected = 연결 안 됨
# Max 24
account-needs-permissions = 새 권한 필요
# The line at the bottom of the window.
# Max 76
saved-right-away = 모든 변경 사항은 바로 저장돼요.
# The line at the bottom, when Spotify's own app plays.
# Max 76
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
# Opens the window that takes over what was played from Last.fm.
importer-menu = Last.fm에서 가져오기…
add-files-menu = 로컬 파일 또는 폴더 추가…
export-menu = 보관함 내보내기…
# Replaces the library with a backup.
restore-menu = 보관함 복원…
# Adds a backup to the library.
merge-menu = 보관함 병합…
edit-menu = 편집
cut-menu = 오려두기
copy-menu = 복사하기
paste-menu = 붙여넣기
select-all-menu = 전체 선택
view-menu = 보기
# In View. In it are the names of the two programs, Retune and Retroamp, to switch between them.
player-menu = 플레이어
controls-menu = 제어
play-pause-menu = 재생/일시 정지
previous-menu = 이전
next-menu = 다음
account-menu = 계정
connect-menu = Spotify에 연결…
disconnect-menu = Spotify 연결 해제
# In the menu Account, only to read: how things are with the account.
status-looking = 계정 확인 중…
status-permissions = 연결됨, 새 권한 필요
status-connected = 연결됨
status-not-connected = 연결 안 됨
window-menu = 윈도우
minimize-menu = 최소화
close-menu = 닫기
# The text of About Retroamp where the system has no window for that.
about-text = Retroamp – Retune을 위한 작은 플레이어
ok-button = 확인

## Restoring or merging a library, in windows of the system

# Name that is suggested for the file of an export. Keep ".json".
export-file-name = Retune Library.json
# Buttons of the window that chooses the file of a backup.
restore-button = 복원
merge-button = 병합
# The question before everything is replaced, and what is below it.
replace-question = 보관함을 대체할까요?
replace-detail = { $count ->
   *[other] 백업의 노래 { $count }곡, 플레이리스트, 설정으로 현재 내용을 대체해요. 이 작업은 되돌릴 수 없어요.
}
# Answers to the question.
replace-button = 대체
cancel-button = 취소

## Get Info: a window about one track

# Name of the window, in its title bar.
# Max 40
info-title = 정보 가져오기
# Names in front of what is known about the track.
# Max 14
info-name = 이름
# Max 14
info-artist = 아티스트
# Max 14
info-album = 앨범
# The number of the track on the album.
# Max 14
info-track = 트랙 번호
# Max 14
info-genre = 장르
# How long it plays.
# Max 14
info-time = 시간
# When the album came out.
# Max 14
info-released = 발매일
# The kind of file, such as MP3.
# Max 14
info-kind = 종류
# How often it was played.
# Max 14
info-plays = 재생 횟수
# Max 14
info-last-played = 마지막 재생
# When it was added to the library.
# Max 14
info-added = 추가일
# Why it is in the library, such as "Local file" or "Saved in Spotify".
# Max 14
info-from = 출처
# In front of "Plays only when you choose it".
# Max 14
info-skipped = 건너뜀
# Where the file is.
# Max 14
info-file = 파일
# Max 14
info-spotify-id = Spotify ID
# In front of "No. Save it to see more".
# Max 14
info-in-library = 보관함
# Below the others, in front of five stars.
# Max 13
info-rating = 별점
# After the stars, when the rating is that of the whole album.
# Max 24
info-album-rating = 앨범 별점
# What stands after those names. The library has the genre { $genre }, and Spotify another one.
info-other-genre = { $genre }(Spotify: { $original })
# The number of a track on an album with more than one disc.
# Max 49
info-on-disc = 디스크 { $disc }의 { $track }번
# Max 49
info-skipped-why = 직접 골랐을 때만 재생
# Max 49
info-not-in-library = 아니요. 저장하면 더 볼 수 있어요
# It was not played yet.
# Max 49
info-never = 없음
# Nobody knows when it was added.
# Max 49
info-unknown-date = 알 수 없음
# After "From". More than one of these can follow each other, with a comma between them.
from-file = 로컬 파일
from-saved-track = Spotify에 저장됨
from-saved-album = 저장한 앨범 “{ $album }”
# It is no longer saved in Spotify, but stays in Retune.
from-retune = Retune에 보관됨
from-unknown = Spotify에서 동기화하면 모두 보여요

## The library window: names of tabs, lists and columns

# Tab with the user's own music. The other tab is SPOTIFY.
# Max 11
library-tab = 보관함
# Headings in the list on the left. Below them are the views and playlists.
# Max 20
my-music = 내 음악
# Max 20
playlists = 플레이리스트
# Views below MY MUSIC.
# Max 22
view-added = 최근 추가된 항목
# Max 22
view-played = 최근 재생한 항목
# Max 22
view-most = 많이 재생한 노래
# Max 22
view-rated = 별점 높은 노래
# Max 22
view-never = 재생한 적 없는 노래
# Names of columns.
# Max 14
column-title = 제목
# Max 14
column-artist = 아티스트
# Max 14
column-album = 앨범
# Max 14
column-genre = 장르
# Max 6
column-year = 연도
# The number of the track on its album.
# Max 7
column-track = 트랙
# The number of the disc.
# Max 6
column-disc = 디스크
# How long the track plays.
# Max 6
column-time = 시간
# How often it was played.
# Max 7
column-plays = 재생 수
# Five stars.
# Max 11
column-rating = 별점
# Max 14
column-last-played = 마지막 재생
# When it was added to the library.
# Max 14
column-added = 추가일
# The kind of file, such as MP3.
# Max 14
column-kind = 종류
# Kilobits per second.
# Max 7
column-kbps = KBPS
# Name of the list of artists.
# Max 20
column-artists = 아티스트
# Max 20
column-albums = 앨범
# Name of the list of tracks, and of the column with how many tracks an artist or album has.
# Max 10
column-tracks = 노래
# Name of the list of albums, singles and compilations of an artist.
# Max 20
column-release = 발매작
# Whether it is an album, a single or a compilation.
# Max 13
column-type = 종류
# The first line of the lists of genres, artists and albums, which chooses all of them.
# Max 20
all-genres = { $count ->
   *[other] 전체({ $count }개 장르)
}
# Max 20
all-artists = { $count ->
   *[other] 전체(아티스트 { $count }명)
}
# Max 20
all-albums = { $count ->
   *[other] 전체(앨범 { $count }개)
}
# In the list of genres: the tracks that have none.
# Max 22
no-genre = 장르 없음
# In the lists: the name of an artist or album is not known.
# Max 17
unknown = 알 수 없음
# Max 17
unknown-artist = 알 수 없는 아티스트
# Max 17
unknown-album = 알 수 없는 앨범

## The library window: the buttons at the bottom, about the selected line. All that are there at one time are in one line, so shorter is better

play-button = 재생
# Puts it after what is already playing. Keep the plus.
add-button = + 추가
# Opens the panel that chooses lists and columns.
columns-button = 열
# Opens the selected album.
open-button = 열기
open-album-button = 앨범 열기
open-artist-button = 아티스트 열기
# Saves it in the user's library at Spotify, or takes it out again. PLAY, + ADD, SAVE TRACK, OPEN ALBUM and MORE can be there together, with at most 40 letters.
save-track-button = 저장
remove-track-button = 제거
save-album-button = 앨범 저장
remove-album-button = 앨범 제거
# Switch with a light: whether the user follows this artist on Spotify.
follow-switch = 팔로우
following-switch = 팔로잉
# Reads more of a long list.
more-button = 더 보기

## The library window: the panel that chooses lists and columns

# Headings in the panel.
# Max 13
lists-heading = 목록
# Max 24
columns-heading = 열
# Below the names of columns, of which some have a gold light, because the window is not wide enough for them.
# Max 53
no-room = 금색 열은 자리가 없어 숨겨졌어요. 클릭하면 보여요.

## The library window: messages next to the buttons at the bottom

# Someone wants to play something that is on Spotify.
says-connect-to-play = 재생하려면 Spotify를 연결하세요
says-added-to-queue = { $count ->
   *[other] “{ now-playing }”에 { $count }곡 추가됨
}
says-track-saved = 노래 저장됨
says-track-removed = 노래 제거됨
says-album-saved = 앨범 저장됨
says-album-removed = 앨범 제거됨
# { $name } is an artist on Spotify.
says-following = { $name } 팔로우 시작
says-not-following = { $name } 팔로우 취소됨
# The list on the left has a line "Connect again" for this.
says-connect-to-follow = 팔로우하려면 왼쪽에서 ‘{ connect-again }’을 고르세요
says-type-first = 먼저 검색어를 입력하세요
says-paste-id-first = 먼저 Client ID를 붙여넣으세요
# The address is on the clipboard.
says-address-copied = 복사됨. Spotify 사이트에 붙여넣으세요.
says-waiting-for-browser = 브라우저에서 Spotify를 기다리는 중…
says-searching = 검색 중…
# How many of all there are the list has so far, such as "20 of 214 tracks".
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

# Button next to the field to search in.
# Max 14
search-button = 검색
# In the empty list, before the first search. SEARCH is that button.
# Max 74
search-hint = 위에 이름을 입력하고 { search-button } 버튼을 누르세요.
# Headings in the list on the left. Below the first is what the user searched for, and below the second the artists that they follow.
# Max 20
searches = 검색 기록
# Max 20
following = 팔로잉
# A line below FOLLOWING that connects the account again, because Spotify wants another permission.
# Max 22
connect-again = 다시 연결
# Goes back to the last page. Keep the arrow.
# Max 10
back-button = ◂ 뒤로
# On the page of an artist: how many albums, singles and compilations there are, and how many of them the user has.
# Max 50
releases = { $count ->
   *[other] 발매작 { $count }개
}
# Max 50
releases-and-mine = { releases }, 내 보관함에 { $mine }개
# In a list of releases: what kind it is.
# Max 13
type-album = 앨범
# Max 13
type-single = 싱글
# Max 13
type-compilation = 컴필레이션
# The kind of a file, such as "MPEG audio file" or "Apple Lossless audio file".
kind-of-file = { $format } 오디오 파일
# In a narrow column: the track is in the user's library.
# Max 8
saved-mark = 저장됨

## The library window: connecting Spotify, in four steps

# Heading.
# Max 60
connect-heading = Spotify를 연결해서 시작하세요
# "App" is an entry that every user makes on Spotify's site for developers. It costs nothing.
# Max 83
connect-step-1 = 1. Spotify 사이트에서 나만의 무료 앱을 만드세요.
# "Web API" and "Redirect URI" are what Spotify's site calls them, in English only. An address with 30 letters follows. Keep the spaces, which put it below the text of step 1.
# Max 53
connect-step-1-details = { "   " }“Web API” 선택. Redirect URI: { $address }
# Opens Spotify's site in the browser.
# Max 22
open-site-button = 사이트 열기
# Copies that address.
# Max 22
copy-address-button = URI 복사
# "Client ID" is what Spotify's site calls it.
# Max 83
connect-step-2 = 2. 그 앱의 Client ID를 여기에 붙여넣으세요.
# Max 11
paste-button = 붙여넣기
# Max 83
connect-step-3 = 3. 브라우저에서 Retune을 허용한 후 돌아오세요.
# The line at the bottom. Spotify Premium is what one pays for.
# Max 100
connect-note = 연결 안 됨. 재생하려면 Spotify Premium이 필요해요.
# Heading, after the account is connected: one permission is still missing.
# Max 60
allow-heading = 한 단계만 더
# Max 98
allow-why = Retune이 음악을 재생하기 전에 Spotify가 한 번 더 물어봐요.
# Max 98
allow-how = 브라우저에서 허용한 후 돌아오세요.
# Opens that page of Spotify.
# Max 22
allow-button = 재생 허용
# Goes on without it for now.
# Max 22
later-button = 나중에

## What Retune itself reports, about reading the library from Spotify. Max does not apply: these scroll through the display of the player

nothing-to-review = 확인할 항목이 없어요.
review-expired = 확인 목록이 그사이에 바뀌었어요. 다시 열어 주세요.
sync-failed = Spotify와 동기화하지 못했어요. 캐시된 보관함은 바뀌지 않았어요. 네트워크가 Spotify를 막고 있을 수 있어요. 다른 네트워크나 VPN으로 다시 동기화해 주세요.
# What is read right now.
syncing-tracks = 저장한 노래 동기화 중…
syncing-albums = 저장한 앨범 동기화 중…
syncing-shows = 저장한 팟캐스트 동기화 중…
syncing-episodes = 저장한 에피소드 동기화 중…
syncing-audiobooks = 저장한 오디오북 동기화 중…
saving-library = 보관함 저장 중…
synced-without-genres = 장르 없이 가져왔어요(Spotify 요청 제한). 장르는 다음 동기화 때 채워져요.
# Only a part of the library could be read. { $next } is one of the three sentences below.
sync-partial = 일부만 가져왔어요. { $next }
# The same, with how far each part got, such as "2 of 5 albums, podcasts pending".
sync-partial-progress = 일부만 가져왔어요({ $progress }). { $next }
# { $time } is a time, such as "14:30" or "29 Dec 2026, 14:30".
partial-goes-on = { $time } 이후 자동으로 마무리돼요.
# "Development Mode" is what Spotify calls the limits for apps of one's own.
partial-quota = Spotify Development Mode 할당량을 다 썼어요. Spotify가 초기화하면 다시 동기화하세요.
# { sync-menu } is the item in the menu File.
partial-later = 마무리하려면 나중에 { file-menu } > { sync-menu }를 선택하세요.
# One part in { $progress }: how many were read of how many.
progress-of = { $section ->
    [albums] 앨범
    [shows] 팟캐스트
    [episodes] 에피소드
    [audiobooks] 오디오북
   *[tracks] 노래
} { $done }/{ $total }
# One part in { $progress }: it has not begun.
progress-pending = { $section ->
    [albums] 앨범
    [shows] 팟캐스트
    [episodes] 에피소드
    [audiobooks] 오디오북
   *[tracks] 노래
} 대기 중

## What Retune itself reports, about Spotify and playing. The display of the player scrolls, but the library window cuts off what is longer than about 45 letters, so shorter is better

client-id-missing = Spotify Client ID가 없어요
connection-changed = Spotify 계정이 바뀌었어요. 다시 시도하세요
sign-in-running = 이미 브라우저에서 Spotify를 기다리는 중
# { $port } is a number that programs talk through.
sign-in-port-taken = 다른 프로그램이 포트 { $port } 사용 중
sign-in-timed-out = 브라우저에서 응답이 없었어요
# The user or Spotify said no in the browser.
sign-in-denied = Spotify가 허용되지 않았어요
sign-in-failed = Spotify에 연결하지 못했어요
sign-in-expired = Spotify 로그아웃됨. 다시 연결하세요
# Playing was allowed for another account than the connected one.
account-mismatch = 다른 Spotify 계정이었어요. 다시 시도하세요
permissions-missing = 새 권한을 위해 Spotify를 다시 연결하세요
browser-not-opened = 브라우저가 열리지 않았어요
# The sign-in is kept in the safe place of the system for passwords.
sign-in-inaccessible = Spotify 로그인 정보를 읽거나 저장할 수 없어요
spotify-unreachable = Spotify에 연결할 수 없어요
spotify-unavailable = Spotify에 문제가 있어요. 나중에 다시 시도하세요
# Spotify allows only so many questions in a time.
spotify-limited = Spotify가 잠시 기다리래요
spotify-limited-until = Spotify가 { $time }까지 기다리래요
quota-used-up = Spotify 할당량을 다 썼어요
quota-used-up-until = { $time }까지 Spotify 할당량 소진
# { $status } is a number such as 403.
spotify-refused = Spotify가 거부했어요(HTTP { $status })
# A change, such as saving an album, may have reached Spotify or not.
change-uncertain = Spotify에서 반영됐는지 확인하세요
playback-rejected = 재생하려면 Spotify Premium이 필요해요
playback-reauthorized = 재생이 다시 허용됐어요. 다시 시도하세요
# Retroamp cannot play music from Spotify by itself.
built-in-unavailable = 지금은 Spotify를 재생할 수 없어요
built-in-restarting = 플레이어 다시 시작 중…
built-in-stopped = 플레이어가 예기치 않게 멈췄어요
file-playback-unavailable = 지금은 파일을 재생할 수 없어요
# When Spotify's own app is to play.
no-spotify-device = 먼저 Spotify 앱을 여세요
no-audio-device = 일시 정지: 쓸 수 있는 오디오 기기 없음
audiobooks-unsupported = 오디오북은 아직 재생할 수 없어요
# { $name } is a track. The next one plays.
track-unavailable = 사용할 수 없음: { $name }
nothing-playing = 재생 중인 항목 없음
no-track-chosen = 재생할 노래를 고르세요
nothing-to-play = 재생할 항목이 없어요
# "Enabled" is what tracks are that are not skipped.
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
# { $cause } is another of these texts. The volume is saved, but the player does not follow it yet.
volume-not-applied = 음량 저장됨, 적용 안 됨: { $cause }
repeat-not-applied = 반복 저장됨, 적용 안 됨: { $cause }
# What played before does not go on.
playback-not-resumed = 계속 재생할 수 없어요: { $cause }

## What Retune itself reports, about the library. As short as those about Spotify

change-not-saved = 변경 사항을 저장하지 못했어요
# Files may be damaged after restoring a backup went wrong. Nothing can be saved until then.
recovery-required = Retroamp를 다시 시작해서 보관함을 복구하세요
# A sync or an import is changing it.
library-busy = 보관함 처리 중이에요. 잠시 후 다시 시도하세요
track-not-in-library = 이 노래는 이제 보관함에 없어요
import-running = 이미 파일을 추가하는 중이에요
# { $file } is the name of the first one.
files-not-added = { $count ->
   *[other] { $file } 등 파일 { $count }개를 추가하지 못했어요
}
# Someone removes a track, but nothing was ever synced.
sync-before-removing = 먼저 Spotify에서 동기화하세요

## What Retune itself reports, about Last.fm, files and starting. As short as those about Spotify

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
list-comma = { ", " }
