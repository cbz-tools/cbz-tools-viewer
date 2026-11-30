# Viewer IPC Contract

## 目的

Library と Viewer は別プロセスで動作する。

Viewer は表示を担当し、
Library は本一覧・お気に入り・削除状態を管理する。

Viewer は要求を送信し、
Library が結果を決定する。

IPCはnamed pipe上で`ViewerToLibrary`と`LibraryToViewer`を送受信する。
通常の要求応答は`request_id`で相関し、通知は応答を待たずに送信する。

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

LibraryのUI entityが要求を処理し、本順序の解決、状態の更新、削除、読書履歴の反映を行う。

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

`RequestFilterState`はLibraryのkeyword filterが有効かを問い合わせる。
`ApplyFilterToken`はfilename tokenを使ってfilterを適用し、`ClearFilter`は解除する。
Libraryがfilter stateを所有して更新し、適用・解除要求にはACKを返す。Viewerはfilter stateを所有せず、
ACK後に`RequestFilterState`で状態を取り直す。

---

### 本移動

```text
RequestNextBook {
    request_id: u64,
}
RequestPrevBook {
    request_id: u64,
}
```

pipe connectionが保持する現在本を基準に次本・前本を要求する。Libraryが移動先を決定し、
`NavigateTo`または`NoMoreBooks`を返す。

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
kind、現在source、open generationが一致する応答でのみ確認ダイアログを開く。
送信失敗、`Error`、不一致応答、切断、10秒timeout、source/generation変更、遅延応答の無効化では
従来どおりダイアログを開かない。接続probeとpending管理は維持するが、probeやキャンセルはSPADを変更しない。

`Spad`は通常SPAD用の隣接本を取得し、`BoundaryPreview`は境界プレビュー用の隣接本を取得する。
これらでは利用可能なprev / nextを`AdjacentBook`で返す。確認確定後の`Delete` / `DeleteAndNext`、
削除後の移動先・SPAD候補の決定は別の要求経路であり、probeの応答には含めない。

---

### 削除

```text
Delete {
    request_id: u64,
    book_id: BookId,
}

DeleteAndNext {
    request_id: u64,
    book_id: BookId,
}
```

`book_id`で現在本を照合して削除を要求する。`Delete`は削除結果を返し、
`DeleteAndNext`は削除後に次の利用可能な本（次がなければ前）への遷移情報も返す。

Archive は file delete、
FolderBook は directory delete とする。

成功時は`Deleted`、削除失敗時は`Error`を返す。

---

### ページ範囲削除後の再構築

```text
RebuildSelectedImagesAsCbzAndNext {
    request_id: u64,
    book_id: BookId,
    delete_entries: Vec<String>,
}
```

現在のArchiveから指定entryを除いてCBZを再構築し、Libraryの順序に従う次の利用可能な本へ移動する。
成功時は`NavigateTo`または`NoMoreBooks`、失敗時は`Error`を返す。
設定が有効な場合、Libraryは再構築したCBZを別Viewerでも開く。

---

### 読書セッション完了

```text
ReadingSessionFinished {
    request_id: u64,
    book_path: PathBuf,
    displayed_any_page: bool,
    reached_end: bool,
    resume_page: Option<usize>,
    page_count: usize,
}
```

Readerの表示・末尾到達・再開ページ・総ページ数をLibraryへ通知し、読書状態と再開位置の更新を依頼する。
応答は`ReadingSessionFinishedAck`だが、これはLibrary側の処理応答であり、永続化成功の保証ではない。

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
```

この3種はすべて応答を持たない。`SourceChanged`はバックグラウンド外部ツールが成功終了した後、
対象本の内容が変わった可能性を知らせる。Libraryは`path`の親が表示中rootと一致するとき、
scan中なら更新を保留し、それ以外はcurrent-directory diff scanを行う。Standalone / Detached /
SnapshotOnly Viewer、foreground tool、失敗時は送信しない。

`CoverChanged`は現在本の表紙設定変更を知らせる。`BookNavigationLanded`は移動先を正常に開いた後、
元の要求とopen attemptの相関ID（`request_id`、`target_request_id`、`open_attempt_id`、`generation`）と
開いた`path`を送る。Libraryはpathを開いた履歴へ反映する。どちらもACKは返さない。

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
}

ClearFilterAck {
    request_id: u64,
}

FilterStateResponse {
    request_id: u64,
    active: bool,
}
```

Apply / Clear ACKは要求を処理したことを通知する。`FilterStateResponse`は現在filterが有効かを返す。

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
    next_path: Option<PathBuf>,
    next_book_state: Option<ViewerBookState>,
    spad_targets: Option<Box<DeleteAndNextSpadTargets>>,
}
```

削除したpathと、利用可能な場合は次のpathとその状態を返す。`Delete`では遷移先情報は空。
`DeleteAndNext`では遷移先のSPAD用prev/next候補も返すことがある。旧Library応答との互換時は
`spad_targets`が空でもよい。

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
Unknown
```

これらはお気に入り更新、削除、またはページ再構築で送出される。現在の送出箇所はすべて
`retryable: false`であり、Viewerは要求を失敗として扱う。

### 予約済みcode

```text
AccessDenied
SnapshotUnavailable
SnapshotPathMismatch
InvalidRequest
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

Libraryは現在のvisible順からnavigation可能なArchive / FolderBookを取り出し、
navigation thumbnail failureとして記録された本を候補から外す。
現在本がその順序にあればその位置を使う。現在本が見えなくなった場合、
`previous_navigation_books`に保持した旧順序上の位置を新しいvisible順のanchorとして使う。
旧順序にanchorがない場合、または候補順が空の場合は、現在pathのdirectoryから
filesystem上の対応本を列挙してfallbackする。これはすべてLibrary内の解決であり、
Viewerが順序を作ることはない。

`DeleteAndNext`は現在本がLibraryのnavigation orderに含まれる場合その順序を使い、
含まれない場合はfilesystemからdirectory内の対応本を列挙する。削除後は次の利用可能な本を優先し、
なければ前の本を選ぶ。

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

本IPC契約に、Archive / FolderBookのnavigation用読み取り専用snapshotはない。
pipe threadはnamed pipeの送受信を担当し、Library側の要求はUI entityへ渡す。
`LibraryWindow.handle_ipc`がUI entity内でLibraryModelを使って要求を解決し、pipe threadは
応答を受け取って送信する。IPC用threadからLibraryModelを直接読み書きしない。

`ImageOrderSnapshot`は別用途で、画像フォルダを開くSnapshotOnly Viewerへ渡す任意の画像順序情報である。
`folder`、`start_image`、`ordered_images`を持ち、Libraryのvisible画像項目から同じfolderの順序を作る。
開始画像がその順序に含まれないなど、整合した順序が作れない場合は省略する。
ViewerはSnapshotOnlyの場合にこの情報で画像フォルダの表示順と開始画像を初期化する。
これはArchive / FolderBook間のnavigation orderではなく、上記の`previous_navigation_books` anchorや
filesystem fallbackとも別のデータである。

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
