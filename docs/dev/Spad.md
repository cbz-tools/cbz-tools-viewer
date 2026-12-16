# SPAD: Adjacent Book Scratchpad

SPADの非圧縮画素はBGRA8契約に従う。画素の生成境界は [ImagePipeline.md](ImagePipeline.md) に定義する。本書はNext/Prev worker、予算、stale判定、promotionの責務を定義する。L1 promotionは唯一所有のFrame集合をmoveし、共有中のFrame集合はownerを維持してGPUI用bufferへコピーする。

## 実装対応

| 構成要素 | メモリ / 実行場所 | 概念 | 主な実装 |
|---|---|---|---|
| SPAD Target State | RAM / UI thread | Next / Prev target | `SpadTargetState` |
| Target Layout Hint | RAM / UI thread | 既存Page Map cacheによるtarget layout | `SpadTargetLayoutHint`, `SpadResolvedDecodeTarget` |
| Next Worker | worker thread | 次本専用BGRA8 decode | `spad-next`, `spad_next_shared` |
| Prev Worker | worker thread | 前本専用BGRA8 decode | `spad-prev`, `spad_prev_shared` |
| SPAD Queue | worker queue | side別single-slot request queue | `send_spad_next_request()`, `send_spad_prev_request()` |
| SPAD Result Receiver | UI thread | side別result drain | `try_recv_spad_next()`, `try_recv_spad_prev()` |
| Early-start Threshold | ViewerDocument preparation / RAM ViewerModel | 本の準備時に媒体別閾値を解決し、Viewer session内で引き継ぐ | `ViewerDocument::open`, `prepare_spad_storage`, `spad_early_start_threshold_percent()`, `inherit_spad_early_start_threshold()` |
| Ready Scratchpad | RAM | promotion候補のBGRA8 | `ready_pages`, `SpadReadyPage` |
| Promotion | UI thread / background executor | 本移動後に適合画素を共通生成経路へ渡す | `take_spad_ready_pages_for_target()`, `promote_spad_ready_pages_to_l1_future()` |
| L1 Future | RAM / UI thread | 生成したRenderImageの保持 | `L1FrameStore::warmup_frames` |

以降は、本文を簡潔にするため次のショートネームを使用する。

```text
SpadTargetState          -> Target
SpadTargetLayoutHint     -> Target layout hint
SpadResolvedDecodeTarget -> Resolved decode target
L1FrameStore::warmup_frames -> L1 Future
```

---

## 概要

SPAD is an adjacent-book scratchpad that prepares a small number of BGRA8 pages from the next and previous books.

SPADは、次本・前本の近いページを少量だけBGRA8として保持する隣接本用Scratchpadである。

SPADは現在本のcacheではない。現在本に対してはL2がStreaming BGRA8 Cacheとして動作する。

```text
L2
    現在本のStreaming BGRA8 Cache

L1 Future
    現在本の未来Texture

L1 History
    表示済みTexture

SPAD
    次本 / 前本のBGRA8 scratchpad
    本移動後にだけL1 Futureへpromotionする準備領域
```

目的は、本移動直後の待ち時間を軽減することにある。SPADのBGRA8は本移動前にはTexture化しない。

---

## 用語

```text
SPAD / Scratchpad
    隣接本用の小さなBGRA8保持領域。

Target
    次本または前本のdecode対象。Next targetとPrev targetは別々の本である。

Ready page
    static BGRA8 decodeに成功し、promotion候補として保持されているページ。

Failed page
    decode失敗、range外、budget不採用などにより再dispatchを抑止するページ。

Exhausted
    targetが明示的にdispatch停止状態になったこと。
    すべてのdispatch停止理由を表すわけではない。

Inflight
    side別workerへ送信済みで、完了を待つrequest。

Promotion
    本移動後にReady BGRA8をL1 FutureへTexture insertする処理。

Target layout hint
    既存Page Map cacheから得たtarget本の表示単位情報。

RenderSignature
    BGRA8を生成したdecode条件の署名。

DisplayRequirement
    現在表示に必要な最低decode条件。
```

---

## BGRA8の受渡し

SPADのReadyに採用する`FrameData`は、デコード後にBGRA8へ正規化済みとする。Next / Prevのworker結果、`SpadReadyPage`、本移動後のFuture供給元で形式を変えない。promotion時に色順を変換したり、毎回R/Bを入れ替えたりしない。

画素は4バイト／pixelとする。target別byte budget、2ページ最低保証、追加割合、ready / failed、session / generation / signatureによるdrop条件は本書の各規則に従う。FutureへのTexture登録時は、共有Frame集合を維持しつつ、唯一所有のFrame集合をmoveする。詳細は [ImagePipeline.md](ImagePipeline.md#コピーと所有権の不変条件) を参照する。

---

## Target管理

TargetはNextとPrevで独立している。

```text
Next target
    次本

Prev target
    前本
```

各Targetはtarget path、entry page、page_count、ready pages、failed pages、current bytes、byte budget、exhaustedを保持する。SPAD全体はsessionとgenerationを持ち、inflightはNext/Prevで別に保持する。予算もTarget別であり、片側が明示的にexhaustedでも反対側は継続できる。

Targetの生成画質は、その隣接本の実効画質を使う。実効画質は本ごとの`quality_override.unwrap_or(app_settings.viewer_quality)`で解決し、現在本のOverrideは引き継がない。画質は任意のPage Map layout hintとは独立にTargetへ保持するため、Page Map missでも要求画質は失われない。dispatch時の`ViewerLoadRequest.quality`と`RenderSignature`には同じTarget画質を使う。Target再構成では既存session / generation / request ID判定が古い結果を棄却し、移動後のpromotionも移動先の`DisplayRequirement`に合う署名だけを採用する。

削除確認前の`AdjacentBooksKind::DeleteDialog`要求はLibrary接続probe専用であり、prev / nextが空の応答を受け取ってもSPAD targetを再構成しない。probeの応答・ダイアログ表示・キャンセルは隣接path、SPAD generation、ready pages、inflight、L2予算を変更しない。`AdjacentBooksKind::Spad`の応答だけが通常のSPAD targetを構成する。`BoundaryPreview`応答は境界プレビューだけを処理し、SPAD target構成には使わない。

Boundary previewはLibrary接続中の通常Viewerでのみ有効で、前ページへの入力が表示上の先頭ページで止まるか、次ページへの入力が最終ページで止まった時点で隣接本を要求する。端ページへの到達だけでは要求せず、ウィンドウ表示とフルスクリーンで使える。スライドショー、単独起動、SnapshotOnly、IPC切断、該当方向の隣接本や表示用サムネイルがない場合はプレビューカードを出さない。カードは明示的な選択で通常の本移動を開始し、通常SPADの隣接pathやtargetは変更しない。ページ移動、Fullscreen状態の遷移、スライドショー開始、IPC切断時には進行中の要求とカード状態を破棄し、遅延応答を表示しない。

削除確定後はLibraryが`Delete`または`DeleteAndNext`を処理する。`DeleteAndNext`の移動先で新しいViewer documentを開く際、削除応答の`spad_targets`から隣接targetを構成する。旧documentのready pagesは実移動先と`DisplayRequirement`が適合する場合だけpromotionし、利用できない場合は従来の通常decode fallbackを使う。確認probeやキャンセルを、この削除後の正当なtarget構成と混同しない。

先行dispatchの媒体別閾値はTarget別ではなくViewer session単位で保持する。`prepare_spad_storage`が有効な本の準備時に`ViewerDocument::open`が現在本のpathから閾値を解決し、`ViewerModel`に保存する。この準備は隣接SPAD targetの解決を待たないため、targetがまだ未確定、または存在しない場合にも媒体判定が行われ得る。本移動で次のViewerModelを作る際は`inherit_spad_early_start_threshold()`が前modelの値を優先して引き継ぐ。`detect_storage_medium_cached`のvolume単位の媒体判定キャッシュと、Viewer session内での閾値の引き継ぎは別の仕組みである。

---

## Worker構成

SPADは2本の専用workerを持つ。

```text
spad-next
    Next本専用worker

spad-prev
    Prev本専用worker
```

Next/Prevは別々の本なので、別queue・別result receiver・別inflightで並列decodeする。

```text
spad_next_shared -> spad-next -> spad_next_result_rx
spad_prev_shared -> spad-prev -> spad_prev_result_rx
```

shared SPAD queueは使わない。Next dispatchを先に試して優先性を維持するが、Prev workerがidleなら同一frameでPrevもdispatchできる。L2 BG workerはSPAD jobに使わない。

---

## 開始条件とdispatch順

SPAD dispatchは、現在本の初回表示がcommit済みで、L2 statusのBookId / generationが現在Viewerと一致することを前提にside別で判定する。

L2が未完了でも、媒体別の先行開始閾値に達した場合は、各隣接本の最低保証2枚だけを先行dispatchできる。

先行開始閾値は次のとおりである。

```text
SSD      25%
HDD      50%
Unknown  25%
```

媒体判定はSPAD targetの設定時ではなく、`ViewerDocument::open`の本の準備時に行う。初回Viewerの`prepare_spad_storage`はLibrary IPC pipeがあり、SnapshotOnlyではない場合だけ有効（`src/gpui_port/window/entry.rs`）。本移動後の準備では`ipc_tx.is_some() && !snapshot_only`を使う。いずれもApp借用外の準備経路で`spad_early_start_threshold_percent()`を呼ぶため、WMIを含む媒体問い合わせをGPUIのApp借用内で実行しない。`configure_spad_targets()`は事前に得た任意の閾値を受け取り、ViewerModelに保持済みの値を使うだけで、媒体判定を実行しない。

L2が未完了の場合、次のいずれかを満たすと最低保証2枚の先行dispatchを許可する。

- SPAD追加予約分を除いたL2 BGRA8 cacheの実使用量が、媒体別閾値に達した。
- 現在本のPage Mapがあり、L2に保持された物理ページ数がPage Map総ページ数の媒体別閾値に達した。

Page Mapがない場合は、ページ数条件を使わない。L2 settled後は媒体別閾値に関係なく、通常どおり追加割合を含む残りのSPAD dispatchを許可する。

```text
現在本の表示commit済み、loading中でなく、displayed_page == requested_page、かつ displayed_page == target_page
L2 statusのBookIdが現在Viewerと一致
L2 statusのgenerationが現在Viewerと一致
L2 settled済み、
またはL2使用率が媒体別閾値以上、
または（Page Mapがある場合）L2保持ページ率が媒体別閾値以上

媒体別閾値:
    SSD      25%
    HDD      50%
    Unknown  25%
```

各sideはside別inflightがなく、targetが存在し、targetが未exhaustedで、target budgetとdispatch可能な候補pageが残る場合にdispatch可能である。

処理順は次のとおりである。

```text
1. result drain
    next result
    prev result

2. dispatch
    nextを先に試す
    prevもidleなら同一frameで試す
```

Next優先は、Next専用workerを確保し、Next dispatchを先に試すことで維持する。PrevはNextのworker slotを奪わない。

---

## Decode sizeとtarget layout

SPADはPage Mapを新規作成しない。既存Page Map cacheがある場合だけ参照する。
Viewer起動時のRAR / CBRまたは7z / CB7 FASTで保存されたPage Mapは後続の参照対象になり得るが、SPAD自身はそのFAST処理を呼び出さない。

```text
Page Map cache hit
    target本のAutoSpreadPlanでentry pageの表示単位を解決する
    単ページならfull幅decode
    見開きならhalf幅decode

Page Map cache miss
    現在本layout基準のdecodeへfallbackする
```

cache hit時のtarget decode sizeは、dispatchとtarget別budget算定で同じResolved decode targetから使用する。AUTOでresume pageが見開き右ページを指す場合は、表示単位のfirst pageをschedule anchorに補正する。

隣接本が7z / CB7の場合も、SPADは保存済みPage Map cacheを読み取り専用で参照する。Library FAST / SLOWまたはViewer起動時FASTで作成されていない場合はcache missとして扱い、Page Mapなしの通常decodeへfallbackする。

SPADは次を行わない。

```text
Page Mapの新規作成
Library Page Map FAST / SLOW生成
Viewer bootstrapのSPADからの直接利用
```

layout hintが得られない場合、またはpromotion時にsignatureが一致しない場合は、通常decodeが表示保証のfallbackになる。

---

## Ready / Failed / Budget / Exhausted

`SpadTargetState`はtargetごとに次を管理する。

```text
ready
    promotion候補のstatic BGRA8。

failed
    decode失敗、range外、budget不採用などの再dispatch抑止。

budget
    targetごとのBGRA8 byte上限。target layoutに対応する2ページ保証と、L2 RAM Cache設定容量に対する追加割合で構成する。

exhausted
    targetが明示的にdispatch停止状態になったこと。すべての停止理由を表さない。
```

decode失敗やrange外は当該pageを`failed`へ記録する。候補枯渇はdispatch可能候補なしとして扱う。SPADのdispatch停止は、exhausted、候補pageなし、budget不足、ready / failed済みなどの組み合わせで決まる。

通常時の追加割合はNext / PrevそれぞれL2 RAM Cache設定容量の5%固定である。Danger Zoneでは隣接本1冊あたり0～30%を保存でき、既定値は5%とし、Next / Prevに同じ割合をそれぞれ適用する。target layoutに対応する2ページ保証はこの割合の外数であり、L2の割合配分からも差し引かない。設定は保存時ではなく、次回Viewer起動時に解決される。

NextとPrevは別Targetなので、片側が明示的にexhaustedでも反対側は継続できる。

---

## Stale result drop

side別result receiverから得た結果は、対応するsideのinflightと照合する。expected side、inflight side、request_id、session、generation、target path、page_count / page range、ready / failed duplicate、static frame、target budgetを検証する。

target変更や本移動後にすでに開始済みのdecodeを物理cancelすることは必須ではない。旧結果は到着時にstaleとしてdropする。

---

## Promotion

SPAD promotionは本移動後だけ行う。

```text
本移動
    ↓
target pathが一致するReady BGRA8を取り出す
    ↓
新ViewerState作成
    ↓
新しい表示条件でRenderSignature / DisplayRequirementを検証
    ↓
適合するものをViewer Coordinatorの共通RenderImage要求へ渡す
    ↓
background workerでRenderImage生成
    ↓
UI threadで現在性・候補順位・容量を再検証
    ↓
表示対象なら確定前保持 → 表示確定 → Historyの順、未来なら現行planに従いL1 Futureへinsert
    ↓
不適合はdropし、通常decodeへfallback
```

SPAD targetが持つpage_count hintは、新ViewerStateの`persistent.page_count`が未確定の場合に採用できる。採用時はspread snapshotをinvalidateする。

SPAD結果はL2 Cacheへ入れない。本移動前にL1へTexture insertしない。Next/Prev専用decode workerは従来どおりBGRA8 Readyまでを担当し、`RenderImage`生成・Texture化をしない。SPAD Readyを本移動後に共通Viewer画像生成Workerへ渡す。初期表示ページのpromotionも同期変換せず、この共通経路を使う。

promotion要求にはrequest ID、document session/open generation/document generation、page、signature、content revision、現在の`DisplayRequirement`、max texture sideを対応付ける。本移動後のSPAD target path・generation・pageと表示適合をUIで再確認してから要求し、Worker完了後も同じ条件と現在表示/Future候補を再確認する。nav_id単独で画像を無効化しない。未開始promotionがVisibleになればVisible優先でdispatchし、同一画素のFuture要求と二重生成しない。Visible需要がないときはFuture候補順位・容量を再計算し、開始時の古い退避計画を流用しない。

`pending_spad_promotions`が本移動後のReady source Arcを保持し、実行中WorkerはそのArcを共有してRenderImageを生成する。表示要求に適合するpending SPAD sourceはDecode要求を省くがL1 GPU hitとしては計上しない。非同期要求キューへ画素を複製して保管しない。採用時はsource Arcをpendingから外す。cancel・stale時はWorker側の一時参照/出力を解放し、現在も有効なSPAD sourceは再要求に備えて保持する。Visible生成失敗時はpending sourceを外して既存decode fallbackを起動する。Viewer終了ではpending sourceと未採用結果を解放する。SPAD Ready・target budget・side別worker数・予約容量は変更しない。

SPAD由来のVisible RenderImageは通常画像と同じ`PendingVisibleDisplay`へ渡す。左右が揃えばsnapshotが所有し、その後に適格な画像をHistoryへ登録する。本移動前のTexture化禁止、SPADのBGRA予算、通常decode fallbackを維持する。SPADのBGRAを解放した後も、現snapshotの画像identityが適合していればrefreshは同じArcを使う。Visible失敗は該当SPAD sourceを解除し、通常の需要解決で代替画像・decode fallbackを選ぶ。代替が終端した場合は既存の表示エラー／retained表示契約に従う。Future-only・stale・cancelledは現在表示エラーにしない。

本移動後のSPAD Readyの現在性を実行中表示需要と照合する。本移動・条件失効時は旧需要へ採用せず、現在の需要でSPADが使えない場合は既存通常decodeへ進む。

SPAD Readyは本移動後にだけ生成する。現行本の世代・物理ページ・署名・content revisionを開始と採用で検証する。最新目標または実行中の表示が必要とするsourceをFuture計画の絞り込みで退役させない。候補外となったFutureは現行計画に従って解放し、Visible fallbackは従来どおりとする。

適合SPADを即時Decodeと独立して昇格する。静止画が確保できた側の旧Decodeを解放し、SPAD生成が失敗した場合は所有中のDecode結果または通常decode fallbackを使う。


---

## L1 / L2との責務境界

```text
L2
    現在本のStreaming BGRA8 Cache
    Policy / Planner / Manager / Cache

SPAD
    隣接本のBGRA8 scratchpad
    target / ready / failed / budget / exhausted / promotion
```

SPADはL2 Policy / Planner / Manager / Cacheへ混ぜない。

```text
SPAD結果をL2へseed insertしない
L2 BG workerをSPAD jobに使わない
SPAD worker側でTexture生成しない
本移動前にL1へinsertしない
```

---

## 全体データフロー

```text
Viewer start / book navigation
        ↓
prepare_spad_storage (Library pipeあり、SnapshotOnlyではない)
        ↓
ViewerDocument::open preparation (App借用外)
        ↓
spad_early_start_threshold_percent(current book path)
        ↓
detect_storage_medium_cached -> SSD / Unknown 25%, HDD 50%
        ↓
ViewerModel threshold (book move時は前session値をinherit)
        ↓
AdjacentBooks(kind=Spad) response
        ↓
SPAD target configure (媒体判定なし)
        ↓
existing Page Map cache read only (optional)
        ↓
L2 media threshold / settled gate
    SSD / Unknown: 25%
    HDD:           50%
        ↓
SPAD dispatch
    ├─ spad-next worker
    └─ spad-prev worker
        ↓
side-specific result drain
        ↓
ready scratchpad / failed / dispatch stop state
        ↓
book navigation
        ↓
take ready for target
        ↓
RenderSignature / DisplayRequirement check
        ↓
L1 Future promotion or drop
        ↓
display commit / fallback decode
```

`DeleteDialog`の接続probe応答と`BoundaryPreview`応答は、このSPAD target構成経路に入らない。
削除後の新しいViewerへの移動では、`DeleteAndNext`応答の`spad_targets`を使う。

---

## 設計原則

- SPADは隣接本だけを扱う。
- SPADは現在本L2に関与しない。
- SPADはBGRA8 scratchpadでありTexture cacheではない。
- SPADは本移動後にのみL1 Futureへpromotionする。
- Next/Prevは別Targetとして並列decodeする。
- 先行開始閾値はLibrary pipeありかつSnapshotOnlyではない本の準備時にApp借用外で解決する。`configure_spad_targets()`は媒体判定をせず、ViewerModelに保存・継承された値を使う。媒体判定キャッシュとViewer session閾値の再利用を区別する。
- Page Mapは既存cacheを参照するだけで、新規作成しない。
- stale resultはdropし、物理cancelは必須にしない。
- fallback decodeを表示保証の最終経路とする。
