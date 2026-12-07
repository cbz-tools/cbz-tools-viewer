# Viewer IPC Contract

## 目的

Library と Viewer は別プロセスで動作する。

Viewer は表示を担当し、
Library は本一覧・お気に入り・削除状態を管理する。

Viewer は要求を送信し、
Library が結果を決定する。

IPCはnamed pipe上で`ViewerToLibrary`と`LibraryToViewer`を送受信する。
通常の要求応答は`request_id`で相関し、通知は応答を待たずに送信する。
接続ごとに FIFO で送信し、応答のある要求では受信を完了してから次のメッセージを送る。

---

## 責務

### Library

以下を所有する。

* 本一覧
* 本順序
* フィルタ状態
* お気に入り状態
* 削除状態

Library が唯一の真実（Source of Truth）である。

Library の UI entity が状態の更新、削除、読書履歴の反映を行う。通常の本移動と隣接本は、
LibraryModel が公開する読み取り専用の順序を使い、Library の pipe worker が解決する。

---

### Viewer

以下を担当する。

* 本の表示
* ページ移動
* UI操作

Viewer は Library 状態を直接変更しない。

Viewerは要求を送り、Libraryからの状態・移動・削除結果を画面へ反映する。

---

## Viewer → Library

### Commands

応答を持つ要求は`request_id: u64`を含み、Libraryの応答も同じIDを返す。
一方向通知と予約済み`Closed`は通常の要求応答に含まれない。

### 状態取得

```text
RequestViewerState {
    request_id: u64,
    current_path: PathBuf,
}
```

現在本の`ViewerBookState`を取得する。応答にはお気に入り・読書状態・開始ページが含まれ、
利用可能な場合は画像フォルダ用の`ImageOrderSnapshot`も含まれる。
Library は現在の要求パスに開始画像が一致する起動時の snapshot を優先し、利用できなければ現在の可視項目から組み立てる。整合する画像順序を作れないときは省略する。

---

### お気に入り切替

```text
FavoriteToggle {
    request_id: u64,
    current_path: PathBuf,
}
```

Library側でお気に入りを切り替え、更新後の状態を返す。対象本を確認できない場合は`Error`を返す。

---

### filename token フィルタ操作

```text
RequestFilterState {
    request_id: u64,
}

ApplyFilterToken {
    request_id: u64,
    token: String,
}

ClearFilter {
    request_id: u64,
}
```

Viewer はメニューを開くたびに `RequestFilterState` で Library の keyword filter が有効かを問い合わせる。
`ApplyFilterToken { request_id, token }` と `ClearFilter { request_id }` は Library の keyword を適用・解除する。Library が検索入力とモデルを更新し、変更があれば可視一覧の再構築と本移動用 snapshot の公開を同期的に完了してから、`ApplyFilterTokenAck { request_id, active }` または `ClearFilterAck { request_id, active }` を返す。`active` はその操作の完了時点で Library モデルの keyword が空でないかを表す。既存の scope は維持される。同じ keyword の指定では既存の一覧と公開済み snapshot を再利用する。

Viewer は保留中の操作と照合した成功 ACK の `active` で表示とメニューを更新する。ACK を契機とする追加照会は発生しない。エラーや ID・型の不一致から成功状態を反映することはない。Library からの自発的な状態配信や定期照会は行わない。ACK の範囲はメモリ上の反映までで、セッションのディスク書き込みは通常の保存経路で行う。

---

### 本移動

```text
RequestNextBook {
    request_id: u64,
    source: PathBuf,
    navigation_generation: u64,
}
RequestPrevBook {
    request_id: u64,
    source: PathBuf,
    navigation_generation: u64,
}
```

Viewer が現在の source と移動世代を渡す。Library が移動先を決定し、解決時の revision を含む
`NavigateTo` または `NoMoreBooks` を返す。cursor と着地の扱いは Navigation Resolution を参照。

Libraryの現在のvisible順からnavigation可能なArchiveとFolderBookを使う。FolderとImageFileは対象外。

---

### 隣接本取得

```text
RequestAdjacentBooks {
    request_id: u64,
    kind: AdjacentBooksKind,
}
```

`kind`は`DeleteDialog`、`BoundaryPreview`、`Spad`のいずれかで、応答にも同じ値が返る。
IPC型・メッセージ形式は全kindで共通。

`DeleteDialog`は削除確認を開く前のLibrary接続probe専用である。Libraryは隣接本検索、
`SettingsStore`読込、`AdjacentBook`生成を行わず、同じ`request_id`と`kind`で
`prev=None`、`next=None`の`AdjacentBooks`を返す。Viewerは同じrequest IDのpending probeに対し、
kind、現在source、open generationが一致する応答だけを処理する。Viewerは応答処理時と、
遅延実行される確認ダイアログの表示直前に、対象が現在の本であることと、開いたときに記録した
既知の`SourceRevision`がディスク上の対象と一致することを確認する。
送信失敗、`Error`、不一致応答、切断、10秒timeout、source/generation変更、遅延応答の無効化では
従来どおりダイアログを開かない。接続probeとpending管理は維持するが、probeやキャンセルはSPADを変更しない。

`Spad`は通常SPAD用の隣接本を取得し、`BoundaryPreview`は境界プレビュー用の隣接本を取得する。
これらでは利用可能なprev / nextを`AdjacentBook`で返す。確認確定後の`DeleteOpenedBook`、
削除後の移動先・SPAD候補の決定は別の要求経路であり、probeの応答には含めない。

`BoundaryPreview`要求は、Library接続中の通常Viewerで、前ページへの移動が先頭ページで止まるか、
次ページへの移動が最終ページで止まったときだけ送信する。端ページに到達しただけでは要求しない。
ウィンドウ表示とフルスクリーンが対象で、スライドショー、単独起動、SnapshotOnly、IPC切断中は対象外。
隣接本がなければカードを表示せず、カードの明示的な選択まで本を開かない。応答は表示用に限り、
通常の隣接pathやSPAD targetを変更しない。

---

### 削除

```text
DeleteOpenedBook {
    request_id: u64,
    book_id: BookId,
    path: PathBuf,
    owner_token: [u8; 16],
    next_book: bool,
}
```

`DeleteOpenedBook` は対象の `book_id`、`path`、実際の ViewerDocument の `owner_token`、`next_book` を渡す。Library は起動した子プロセスの PID に一致する pipe peer と、対象そのものの path・同一性・revision に結び付いた capability を照合し、要求元の実際の所有者だけを除外する。推測上の移動先で所有権を代用しない。別 Viewer の所有や gate 競合は `BookOpenInViewer` / `BookAccessBusy`、検証失敗は `InvalidRequest` / `FileNotFound`、ファイル操作失敗は `DeleteFailed` などで返す。

Archive はファイル、FolderBook はディレクトリを削除する。成功は `Deleted` を返す。
ディレクトリ削除の一部が失敗したときは、保護した範囲で実際に消えたパスの設定を整理し、
Viewer には `DeleteFailed` を返す。Library の一括削除でも、失敗前に消えたパスは設定整理の対象となる。

#### 実際に開いている本の保護

ViewerDocument は設定・カタログの読み込み前に Windows の共有 runtime にあるパスキー付き lease を取得し、本の入れ替え、破棄、または失敗した移動からの復元まで保持する。Standalone、SnapshotOnly、切断済み Viewer も対象。SPAD の準備は lease を取得しない。Library の削除は全対象の gate を先に取得し、ディレクトリでは配下の所有者も確認する。単独画像の削除では画像パスに加えて親フォルダを実際に開いた所有者を確認する。調整不能時は操作を拒否する。保護の範囲は同じ runtime とパスキーで協調するプロセス間。

---

### ページ範囲削除後の再構築

```text
RebuildSelectedImagesAsCbz {
    request_id: u64,
    book_id: BookId,
    path: PathBuf,
    owner_token: [u8; 16],
    expires_at_unix_ms: u64,
    delete_entries: Vec<String>,
}
```

`RebuildSelectedImagesAsCbz` は対象の `book_id`、`path`、`owner_token`、開始期限 `expires_at_unix_ms`、除外する `delete_entries` を渡す。Library UI 側で要求元と対象を照合し、入力・出力双方を保護してから、指定 entry を除いた CBZ を作成する。開始期限は処理を始められるかを判定するために使う。既存の CBZ 出力先がある場合は上書きせず拒否する。再構築では、transaction用一時ファイルへ元の更新時刻を設定してから置換する。RAR/CBRからCBZへの変換も同じ扱いとする。

#### 旧設定の整理と書き戻し

本の削除では、保護した対象パスと該当する配下から旧 Book Settings のキーを特定し、ファイル操作の結果に従って最新の保存内容へ cleanup をマージする。古い無関係な alias は探索対象外。ソースの世代と同一性を検証し、別の本や削除済みの本の設定を書き戻さない。
一括削除では保存済みキーを字句上のパスで一度索引化し、保護した削除対象と配下だけを確認する。

#### 再構築後の状態

再構築をcommitした後だけ、旧パスから出力パスへ本設定を移す。お気に入り、グループ、履歴、表示方向、画質、見開きなどは維持し、古い表紙選択と読書位置・読書状態は消去する。Libraryは既存行をその位置で置き換え、出力のサムネイルを再生成する。旧・新BookIdの画像、Thumbnail、Page Map artifact generationとcacheを無効化し、書き込みgateの下で遅れて完了した旧jobが再作成しないようにする。

`ReadingSessionFinished` は `SourceIncarnation` と同じpath gateを検証して書き込む。再構築中は旧generationの書き込みを待たせ、置換後は元ファイル同一性が一致しないため、遅れた旧Viewerの保存が移行済み設定を上書きしない。元のsession ACKはrequest ID / open generationで照合し、commit後に退役したdocumentのACKは受理しない。

---

### 読書セッション完了

```text
ReadingSessionFinished {
    request_id: u64,
    book_path: PathBuf,
    source: Option<SourceIncarnation>,
    displayed_any_page: bool,
    reached_end: bool,
    resume_page: Option<usize>,
    page_count: usize,
}
```

Readerの表示・末尾到達・再開ページ・総ページ数をLibraryへ通知し、読書状態と再開位置の更新を依頼する。
Library は source を持つ通知についてバックグラウンドでソースを検証して保存を試み、
UI 側は設定を読み直して可視一覧を更新する。応答の `ReadingSessionFinishedAck` は永続化成功を保証しない。

通常の単独ViewerはIPC通知を使わず、通常終了時に同じ表示済みセッションsnapshotを
`SettingsStore::update_reading_session_on_disk`へ渡す。書き込みはバックグラウンドで行い、
既存のBook Settingsロックと`SourceIncarnation`検証を使い、完了後にウィンドウを閉じる。
画像が一度も表示されていないsessionは保存しない。SnapshotOnlyとLibrary IPC切断時の
fallbackではこの書き込みを行わず、接続中のLibrary IPC経路は従来どおりである。
resume設定は起動時の開始位置だけを制御し、表示中の進捗記録には影響しない。Page Mapには依存しない。

---

### 同期通知（fire-and-forget）

```text
SourceChanged {
    path: PathBuf,
}

CoverChanged {
    current_path: PathBuf,
}

BookNavigationLanded {
    request_id: u64,
    target_request_id: u64,
    open_attempt_id: u64,
    generation: u64,
    path: PathBuf,
}

ShowBookDeletedInLibrary {
    request_id: u64,
}
```

この4種はすべて応答を持たない。`SourceChanged`はバックグラウンド外部ツールが成功終了した後、
対象本の内容が変わった可能性を知らせる。Libraryは`path`の親が表示中rootと一致するとき、
scan中なら更新を保留し、それ以外はcurrent-directory diff scanを行う。Standalone / Detached /
SnapshotOnly Viewer、foreground tool、失敗時は送信しない。

`CoverChanged`は現在本の表紙設定変更を知らせる。`BookNavigationLanded`は移動先を正常に開いた後、
元の要求とopen attemptの相関ID（`request_id`、`target_request_id`、`open_attempt_id`、`generation`）と
開いた `path` を送る。Library は着地した本を履歴と選択へ反映する。
`ShowBookDeletedInLibrary` は Viewer を閉じる経路で削除成功を Library に知らせる。

`Closed`はViewerからの明示的close通知として型に残る予約メッセージで、通常のViewer closeでは送信しない。
通常運用ではnamed pipeの切断をcloseとして扱う。`Closed`を受信したpipe threadは接続を終了する。

```text
Closed
```

フィールドは持たない。

---

## Library → Viewer

### 状態応答

```text
ResponseViewerState {
    request_id: u64,
    book_state: ViewerBookState,
    image_order_snapshot: Option<ImageOrderSnapshot>,
}
```

要求と同じ`request_id`で`ViewerBookState`を返す。`image_order_snapshot`は利用可能なときだけ含む。

---

### お気に入り更新応答

```text
FavoriteToggleResponse {
    request_id: u64,
    favorite_state: ViewerFavoriteState,
}
```

更新後の状態を返す。`favorite_state`は`Unknown`、`Off`、`On`のいずれか。

---

### filename token フィルタ操作応答

```text
ApplyFilterTokenAck {
    request_id: u64,
    active: bool,
}

ClearFilterAck {
    request_id: u64,
    active: bool,
}

FilterStateResponse {
    request_id: u64,
    active: bool,
}
```

Apply / Clear ACK の `active` は操作完了時の Library の keyword 状態を返す。`FilterStateResponse`は現在filterが有効かを返す。

---

### 読書セッション完了ACK

```text
ReadingSessionFinishedAck {
    request_id: u64,
}
```

Libraryが読書セッション完了通知を処理したことを応答する。ディスクへの永続化成功を示すACKではない。

---

### 本移動

```text
NavigateTo {
    request_id: u64,
    revision: u64,
    path: PathBuf,
    book_state: ViewerBookState,
}
```

Libraryが決定した移動先pathとその`ViewerBookState`を返す。対象はArchiveとFolderBookである。

---

### 削除完了

```text
Deleted {
    request_id: u64,
    deleted_path: PathBuf,
    settings_cleanup_error: Option<String>,
    next_path: Option<PathBuf>,
    next_book_state: Option<ViewerBookState>,
    spad_targets: Option<Box<DeleteAndNextSpadTargets>>,
}
```

削除したパス、設定整理に失敗した場合の警告、利用可能な場合は次のパスとその状態を返す。
`next_book: false` では遷移先情報は空。`next_book: true` では遷移先の SPAD 用 prev/next 候補も返すことがある。旧Library応答との互換時は
`spad_targets`が空でもよい。

Viewer は、本削除の `Deleted` / `Error` と再構築の `RebuildFinished` / `Error` を、
`request_id`が保留中の操作と現在のダイアログの処理中要求に一致し、応答型がその操作に対応し、
要求時の対象パスとopen generationが現在のViewerと一致する場合に限り受理する。
`Deleted`では`deleted_path`も要求時の対象パスと一致する必要がある。
本削除の成功通知は、有効な`Deleted`を受理したViewerが次の本を開く場合はViewerに表示する。
閉じる場合は同じ`request_id`の一方向メッセージ`ShowBookDeletedInLibrary`を送り、
Library側の接続は閉じる経路の`Deleted`を返した要求と照合して一度だけ表示を許可する。

---

### 再構築結果

```text
RebuildFinished {
    request_id: u64,
    outcome: RebuildOutcome,
}
```

要求元や対象の初期照合で拒否した場合は `Error` を返す。`RebuildFinished` の `outcome` は以下の結果を持つ。

- `OriginalIntact { message }` は操作の拒否、または元の対象が健在と確認された失敗。Viewer は `SourceIncarnation` が同一なら現在の本を保持して続け、同一性を確認できなければ退役させる。
- `Committed { output, reopen_allowed, warning }` はディスク上の再構築が成立した結果。旧 ViewerDocument を退役させ、成功時は同じ Viewer が次に残るページ（末尾削除なら最後のページ）から開き直す。Libraryの設定移行、再スキャン、source generationの処理が開き直し可能な場合に `reopen_allowed` を立てる。commit後のcleanup・scan・fresh FAST Page Map・openの失敗は再構築前に戻ったことを意味せず、Viewerは更新済みだが開き直せないことを表示する。隣接本への移動や別Viewerの起動は行わない。
- `InspectDisk { message }` はディスク状態の確認が必要な結果。Viewer は再構築の再送を止める。応答の timeout・切断でも確定できない結果は再送せず、元のパスと出力を確認する。本削除の未確認結果も同一対象に対する再送を止める。遅れて届いた結果で打ち切った要求を完了させない。

---

### 隣接本情報

```text
AdjacentBooks {
    request_id: u64,
    kind: AdjacentBooksKind,
    prev: Option<AdjacentBook>,
    next: Option<AdjacentBook>,
}
```

要求の`kind`を含めて前後の本を返す。`DeleteDialog`では接続確認のみを示すためprev / nextは
ともに空。`Spad`と`BoundaryPreview`では各`AdjacentBook`がpath、book state、任意のpage countを持つ。

---

### 本なし

```text
NoMoreBooks {
    request_id: u64,
    revision: u64,
}
```

移動先が存在しない。

---

### エラー

```text
Error {
    request_id: u64,
    code: IpcErrorCode,
    retryable: bool,
}
```

要求処理に失敗した。

すべての応答は対応する要求の`request_id`を返す。

---

### 共通データ型

```text
ViewerBookState {
    favorite_state: ViewerFavoriteState,
    reading_state: ReadingState,
    start_page: Option<usize>,
}

ViewerFavoriteState = Unknown | Off | On
ReadingState = Unread | Reading | Read

ImageOrderSnapshot {
    folder: PathBuf,
    start_image: PathBuf,
    ordered_images: Vec<PathBuf>,
}

AdjacentBook {
    path: PathBuf,
    book_state: ViewerBookState,
    page_count: Option<u32>,
}

DeleteAndNextSpadTargets {
    prev: Option<AdjacentBook>,
    next: Option<AdjacentBook>,
}

AdjacentBooksKind = DeleteDialog | BoundaryPreview | Spad
```

`request_id`は通常の要求と応答を結び付ける。`BookNavigationLanded`にも要求・open attemptの
相関IDが含まれるが、これは一方向通知であり応答を持たない。

`ReadingSessionFinishedAck`は完了通知の処理応答であり、ディスクへの読書状態・再開位置の永続化成功を保証しない。

---

## エラー分類

### 現行のError応答

```text
FileNotFound
DeleteFailed
BookOpenInViewer
BookAccessBusy
InvalidRequest
Unknown
```

これらはお気に入り更新、本削除、または再構築の初期照合で送出される。現在の送出箇所はすべて
`retryable: false`であり、Viewerは要求を失敗として扱う。

### 予約済みcode

```text
AccessDenied
SnapshotUnavailable
SnapshotPathMismatch
```

現在のLibrary handlerはこれらを送出しない。`SnapshotUnavailable`と`SnapshotPathMismatch`は
retry可能な型契約として残るが、現行navigation resolutionでは通常送出しない。
`Error.retryable`がtrueとなるcodeもこの2種であり、現行の送出箇所では使われていない。

---

## Navigation Resolution

本移動は Library が解決する。

```text
Viewer
↓
RequestNextBook
↓
Library
↓
NavigateTo
↓
Viewer
```

Viewer は移動先を決定しない。

現在本が現在の順序にあればその位置を使う。現在の順序に本があり、現在本の位置を直前の順序で特定できる場合はその位置を anchor に使う。それ以外は同じディレクトリを filesystem から列挙する。利用可能な候補を確認し、候補の読書状態・再開ページ・既知のページ数には必要に応じてその場で読み込んだ `SettingsStore` を使う。filesystem と保存済み Book Settings は snapshot に含まれない。解決中に新しい snapshot が公開されていれば worker は新しい参照で解決し直す。

- `RequestNextBook` / `RequestPrevBook` は要求の source と navigation generation を持ち、`NavigateTo` または `NoMoreBooks` に解決時の revision を含める。同じ接続・世代・revision の連続操作では直前に解決した候補を cursor に使う。revision や世代が変われば要求の source を使う。
- Viewer は最後に開いた本、最新の移動要求、その revision の直近の有効候補、実際の open attempt を区別する。古い要求は有効な候補として記録できても、そのまま画面を切り替えない。最新要求が境界に達した場合は同じ revision の直近候補を使い、対応する open attempt が動作中なら維持する。新しい本が開けなければ保持していた本を復元し、読書追跡を再開する。失敗・キャンセルで世代が変わると以前の cursor は使われない。通常移動の履歴と Library の選択は有効な open attempt が着地した後の `BookNavigationLanded` で反映する。
- `RequestAdjacentBooks` の `Spad` と `BoundaryPreview` は接続が保持する着地済みのパスを基準とし、`AdjacentBooks` に同じ kind、利用可能な前後の本、その状態と任意のページ数を返す。削除・再構築の成功応答に次のパスがある場合、pipe はそのパスを基準に更新して cursor を破棄する。

継続を要求した場合は Library UI 側が削除前の順序（対象が順序にない場合は filesystem の順序）から次を優先し、なければ前を選ぶ。

---

## Favorite Resolution

お気に入り状態は Library が管理する。

```text
Viewer
↓
FavoriteToggle
↓
Library
↓
FavoriteToggleResponse
↓
Viewer
```

Viewer は表示のみ更新する。

---

## Snapshot

`LibraryModel` は本移動用の読み取り専用 `NavigationSnapshot` を公開する。snapshot は revision、順序の方針変更を追跡する内部 revision、フィルタ・ソート済みの現在と直前の本順序、正規化したお気に入りパス集合、再開設定を持つ。順序の対象は navigation 可能な Archive / FolderBook で、navigation thumbnail failure を除く。pipe worker は snapshot の参照を取得し、Library の UI entity やモデルを直接読み書きせずに通常の本移動と隣接本を解決する。

`ImageOrderSnapshot`は別用途で、画像フォルダを開くSnapshotOnly Viewerへ渡す任意の画像順序情報である。
`folder`、`start_image`、`ordered_images`を持ち、Libraryのvisible画像項目から同じfolderの順序を作る。
開始画像がその順序に含まれないなど、整合した順序が作れない場合は省略する。
ViewerはSnapshotOnlyの場合にこの情報で画像フォルダの表示順と開始画像を初期化する。
有効な画像順序を適用した場合、その順序で求めた開始位置が CLI の初期インデックスに優先する。
画像順序を適用しない場合、再開ページは初期ロード前かつ CLI の開始ページ指定がない場合に使う。
画像順序と Archive / FolderBook の navigation snapshot は別々に扱う。

Library の通常起動では接続済み Viewer が本移動、関連状態取得、お気に入り、フィルタ、Library 経由の削除・再構築を利用する。履歴経由には pipe を持たない起動があり、Standalone・Detached・切断時には接続を必要とする操作を利用できない。SnapshotOnly では画像順序用の状態取得が可能だが、Viewer の通常の本移動・お気に入り・フィルタ・Library 経由の削除操作は無効。表紙変更や読書セッション通知はそれぞれの既存条件に従う。これらの起動モードによる機能制限は Viewer 側の操作条件であり、pipe peer の確認は削除・再構築権限に別途使用する。

`SnapshotUnavailable`と`SnapshotPathMismatch`は予約済みerror codeであり、
現行navigation resolverが使うnavigation snapshotの失敗通知ではない。

---

## 設計原則

```text
Library が状態を管理する

Viewer は要求を送信する

Library が結果を決定する
```

この原則を維持する。
