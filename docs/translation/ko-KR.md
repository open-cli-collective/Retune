# Korean (ko-KR) glossary for Retune and Retroamp

The translator's working memory for Korean. Same structure as
[de-DE.md](de-DE.md). **Needs a native speaker's review**: the choices below
follow Apple's and Spotify's Korean conventions as remembered, not as checked.

## Voice

- Written by a Korean music lover who used iTunes and Winamp: friendly, light,
  clear. Not a translation of the English or the German.
- Retune: polite and calm. Retroamp: short labels in Hangul. Latin names in
  labels (SPOTIFY, RETROAMP) stay in capitals.

## Form of address

**해요체** (polite informal: *~해요*, *~했어요*, *~하세요*) for every sentence.
Spotify Korea and Korean consumer apps such as Kakao and Toss speak 해요체 to
their users. Apple Korea leans toward the formal 합니다체/하십시오체 (from
memory). For a playful music player, 해요체 is the natural choice and still
respectful. 반말 (plain speech) would be rude.

The user is not addressed with a pronoun; *내* ("my") is used where the user's
own things are meant (*내 음악*, *내 설정*). Buttons and menus use noun forms
(*추가*, *재생*, *정보 가져오기*). Requests use *~하세요* or *~해 주세요*, and
"Try again" is *다시 시도해 주세요*.

**Rule for every later language** (from de-DE): each language and region
decides its own form, from how music and consumer apps address people there.

## Form and typography

| Topic | Rule | Example |
| --- | --- | --- |
| Spacing | Korean word spacing (띄어쓰기) | *노래 병합* |
| Particles after product names | *Retune* (리튠, ends in a consonant) takes 을/이; *Retroamp* (레트로앰프, ends in a vowel) takes 를/가 | *Retroamp를 다시 시작* |
| Side-by-side values | Put a separate value in parentheses so two amounts never read as one phrase | *(다른 음질 0.2GB)* |
| Particles after placeholders | Avoid: the particle's form depends on the last sound of the value. Reword (*보관함에서 {name} 제거*), use an invariant particle (*에*, *의*, *까지*), or as a last resort *을(를)*, *이(가)* | *포트 {port}이(가) 사용 중* |
| Quotes | “ ” around names; ‘ ’ around UI terms | *‘제거한 노래’* |
| Ellipsis | `…` after the word | *불러오는 중…* |
| Units | No space: *2GB*, *320kbps*, *50%*, *35분* | |
| Counters | 곡 (tracks), 개 (albums, items), 명 (artists, people), 권 (books) | *앨범 3개* |
| "x of y" | *x/y* | *20/214곡* |
| Plurals | Only `other` | `{count, plural, other {#곡}}` |
| Retroamp width | Hangul is 1.66 Latin letters wide; limits checked with that factor | |
| Windows access keys | Appended in parentheses, only in the Windows/Linux variant of a PLATFORM() selector | *잘라내기(&T)* |

## Vocabulary

| English | Retune | Retroamp | Why / notes |
| --- | --- | --- | --- |
| library | 보관함 | 보관함 | Apple Music Korea. Spotify says *라이브러리*. Close call; *보관함* matches the iTunes heritage. |
| playlist | 플레이리스트 | same | |
| track | 노래; counter 곡 | 노래 | |
| title / name | 이름 | 제목 | |
| artist / album / genre | 아티스트 / 앨범 / 장르 | same | |
| rating | 별점 | 별점 | |
| play count | 재생 횟수 | 재생 수 (column) | |
| last played | 마지막 재생 | same | |
| views | | 최근 추가된 항목, 최근 재생한 항목, 많이 재생한 노래, 별점 높은 노래, 재생한 적 없는 노래 | |
| shuffle / repeat | 셔플 / 반복: 전체·끔·한 곡 | 셔플 / 반복; repeat one *1곡 반복* | |
| queue | 재생 대기열 | “지금 재생 중” list | |
| now playing | 지금 재생 중 | same | |
| sync | 동기화 | same | |
| import / export | 가져오기 / 내보내기 | | |
| match (Last.fm) | 일치 / 일치 안 함 / 모호함 | | |
| scrobble | 스크로블 | 스크로블 | Last.fm Korea. |
| local file | 로컬 파일 | 로컬 | |
| sign in / connect | 로그인; 연결 / 연결 해제 | same | |
| preferences | 환경설정 | 환경설정 | |
| Get Info | 정보 가져오기 | same | iTunes Korea. |
| column browser | 열 브라우저 | | |
| overlay | 내 정보; *정보 저장*; "your overlay wins" → *내 설정이 우선* | | |
| shadow | 미러링; 미러 | | |
| merge / recording | 병합 / 음원 | | |
| sequential playback | 연속 재생; exclude → 건너뛰기 | 건너뜀 | |
| removed tracks | 제거한 노래 | | |
| follow | 팔로우 / 팔로잉 | same | Spotify Korea. |
| release | 발매작 | 발매작 | |
| compilation | 컴필레이션 | same | |
| audiobook / episode / chapter | 오디오북 / 에피소드 / 챕터 | | |
| show (podcast) | 프로그램 | | |
| Discover Weekly / Release Radar | kept in English, in “ ” | | Confirm the names Spotify Korea uses. |
| saved mark | | 저장됨 | |
| quota / rate limit | Spotify Development Mode 할당량; Spotify 요청 제한 | | |
| artwork | 아트워크 | | |
| OK | 확인 | 확인 | Korean dialogs say 확인. |

## Menus and standard items

| English | macOS | Windows / Linux |
| --- | --- | --- |
| File / Edit / View / Window / Help | 파일 / 편집 / 보기 / 윈도우 / 도움말 | same |
| Controls / Account | 제어 / 계정 | same |
| Quit | Retune 종료 | 끝내기(&X) |
| Undo / Redo | 실행 취소 / 실행 복귀 | same |
| Cut / Copy / Paste / Select All | 오려두기 / 복사하기 / 붙여넣기 / 전체 선택 | 잘라내기(&T) / 복사(&C) / 붙여넣기(&P) / 모두 선택(&A) |
| Minimize / Zoom / Close | 최소화 / 확대/축소 / 윈도우 닫기 | 최소화(&M) / 최대화(&X) / 닫기 (Win), 창 닫기(&L) (Linux) |

## Error messages

*~하지 못했어요.* + *보관함은 바뀌지 않았어요.* + *다시 시도해 주세요.*
"Couldn't confirm X" → *X했는지 확인하지 못했어요.* Network: *다른 네트워크나
VPN으로 다시 시도해 주세요.*

## Last.fm importer

| English | Translation |
| --- | --- |
| batch | 묶음 |
| import queue | 가져오기 대기열 |
| accept / apply | 수락 / 적용; *Retry Apply* → *다시 적용* |
| match (noun) / map / unmapped | 일치 항목 / 일치시키기 (action, as in buttons) / 일치 안 함 |
| source track / row | Last.fm 노래 / Last.fm 행 |
| count merge | 합산 |
| Sum / Use highest / Zero | 합계 / 최댓값 사용 / 0 |
| Likely / Low / Multiple matches | 가능성 높음 / 낮음 / 여러 후보 |
| Same songs / Superset / Unclassified | 같은 노래 / 노래가 더 많음 / 미분류 |
| show/hide flow | 출처 보기 / 숨기기 |
| control mode | 키보드 조작 |
| Singles (batch) | 개별 노래 |
| additional matches | 추가 일치: {change} |
| followers | *팔로워: {count}* |

## Quoting buttons

- Messages that name a button quote its exact text (*Accept All Imports*, *Retry Apply*, *Import full album*).

## Avoid

- 합니다체 in messages; 반말.
- A particle right after a placeholder.
- *트랙* for a track, except the track number; *곡* as a noun on its own
  (only as a counter).

## Unsure: for a native speaker to check

- The whole file, especially *보관함* vs *라이브러리*, *미러링* for shadow,
  *연속 재생* for sequential playback, and *음원* for recording.
- The macOS menu names 오려두기 / 복사하기 (from memory of macOS).
- Whether Spotify Korea translates Discover Weekly and Release Radar.
- P011 (the "missing tracks" question) uses only the outer count, because
  Korean needs only the `other` form.
