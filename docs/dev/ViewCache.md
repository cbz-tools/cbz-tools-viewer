# GPUI Entity と View Cache

本書はViewerとLibraryの表示責務、View Cacheの適用範囲、入力・レイアウト・画像寿命に関する設計契約を定義する。キャッシュ構成やEntity間の責務を変更するときは、描画結果だけでなくイベントと描画外の処理も確認する。

## 概要

Entity分離は、状態と表示責務を子Entityへ分け、親との間を入力とイベントで接続する設計である。Coordinatorはデータや非同期処理を所有し、子Entityは渡された入力を描画して操作を親へ通知する。Entityを分けても、親の無関係な更新で子のrenderが起きることはある。

View Cacheは、GPUIがViewのlayout／paint結果を再利用する最適化であり、状態や処理の所有権を分ける仕組みではない。入力差分だけでなく、Entity内状態、操作状態、寸法、テーマなど、表示に影響する変化をキャッシュ境界へ伝える必要がある。

## 構成と責務

| 構成 | 主な責務 |
|---|---|
| Viewer Coordinator | Document、ページ処理、Worker／IPC、非同期静止画生成要求と結果採用、Frame Store、画像のpin／drop順序、表示Entity向け入力を管理する。 |
| Viewer RenderImage Worker | BGRA8 FrameDataからCPU上のRenderImageだけを生成し、request ID付き結果を弱Entityへ返す。Window/App、L1/L2/SPAD状態、GPUを操作しない。 |
| Library Coordinator | 蔵書・履歴データ、Worker／IPC、ファイル操作、世代・要求、サムネイルStore、表示入力、Cards／Details／History需要を管理する。 |
| 表示Entity | 入力を描画し、表示を変える操作を自身の状態または親へのイベントとして扱う。モデルやWorkerを直接変更しない。 |
| Presentation Update | Libraryの状態変化を描画前に表示入力へ反映し、必要な差分通知と需要reconcileを行う。 |
| View Cache | 明示された境界内でGPUIのlayout／paint結果を再利用する。Coordinatorの処理やデータ更新は代行しない。 |

子Entityからモデル、Worker、IPCを直接変更しない。操作はEventEmitterとCoordinatorへの購読経路で返す。LibraryのPresentation Updateは状態・Window boundsなどの既存イベントから進み、子Entityのrenderを処理の駆動源にしない。

## キャッシュ構成

| 画面 | 部品 | Cache | 理由・契約 |
|---|---|---:|---|
| Viewer | Toolbar／Header | あり | Canvasのページ更新から表示を分離する。 |
| Viewer | HELP | あり | ページ領域に重ねる独立した表示境界とする。 |
| Viewer | Dialogs | あり | Window上のmodal表示と入力状態を既存Entityに保つ。 |
| Viewer | Progress Row、Canvas | なし | ProgressはWindow状態に応じて配置が変わり、CanvasはFrame Storeの画像pinとGPU drop順序を維持する。 |
| Library | Toolbar、Tabs | あり | Coordinatorの頻繁な更新から独立した表示境界とする。 |
| Library | Tree | あり | VirtualList、スクロール、展開、選択などをTree Entityの入力・イベントで更新する。 |
| Library | History | あり | 履歴入力差分とHistory Entityの状態変化で無効化する。 |
| Library | Filter | なし | 可変自然高の内容を外側のスクロール領域が所有する。固定された境界では内容高とスクロール範囲の契約を保てない。 |
| Library | Cards／Details、Preview、Dialogs、Coordinator | なし | CardsとDetailsは同じGrid Entityと共通モデルを使い、親子更新、画像寿命、需要、modal状態の境界を維持する。 |

キャッシュ適用範囲は表示責務とレイアウト契約に基づく。キャッシュのない部品へ一律に適用しない。特にFilterは、可変高の内容を含めたスクロール範囲を保つ別のレイアウト設計が成立するまで通常配置とする。

## レイアウト契約

親は各境界の位置と利用可能な幅・高さを割り当てる。キャッシュされた子Entityは、その割当て内を満たす。子の自然高が必要な構成では、キャッシュ境界が内容高や外側のスクロール範囲を暗黙に推定すると考えてはならない。

| 境界 | 外側が所有するもの | 内側が満たすもの |
|---|---|---|
| Viewer Toolbar／Header | Window root上の位置と利用幅 | 割当て幅内のToolbar表示 |
| Viewer HELP | ページ領域、overlay順序 | 割当て領域内の案内表示 |
| Viewer Dialogs | Window全体のmodal配置と表示条件 | modal内容、focus、key入力 |
| Library Toolbar／Tabs | Coordinator／左pane内の位置、隣接する境界との間隔 | 割当てられた表示領域 |
| Library Tree／History | 左paneの幅と残り領域、Tabsやdividerとの配置 | 境界内のroot、一覧、VirtualList、スクロール表示 |

幅・高さ、余白、flex配置、最小寸法、overflow、クリッピング、スクロール領域の所有者を境界の内外で一致させる。Windowやpaneのresizeでは、親割当てと子の実寸が追随し、内容が正しく配置されることを保証する。flex配置であることだけをキャッシュ時のレイアウト等価性の根拠にしない。

## 入力更新と無効化

Coordinatorは表示に関わる入力をsnapshotとして発行し、前回値との差分があるEntityだけを更新してnotifyする。入力には一覧・選択・進捗・存在状態・画像・言語・テーマ・HUD・表示状態・ペイン寸法など、そのEntityの表示に必要な情報を含める。非表示中も入力の現在性を保ち、再表示時に古いsnapshotを使わない。

Entity内のhover、focus、選択、タブ切替、展開などが表示に影響する場合は、EntityまたはGPUIの既存イベント経路から無効化する。テーマ変更、Window／pane resize、表示／非表示も入力または境界の更新として扱う。入力比較だけでは、Entity内状態やWindow環境の変化を検出したことにならない。

HistoryはCoordinatorの履歴一覧・行レイアウト再利用を使い、全履歴の画像mapを毎回複製しない。画像mapの変更はHistory画像入力の無効化に使い、履歴内容に対する需要revisionとは別に管理する。両者の役割を混同せず、実際の入力差分がないときに無用な通知を発行しない。

## Library表示モード

Libraryの表示モードは `CardsHudOn`、`CardsHudOff`、`Details` の3値を設定へ保存する。既存の `library_hud_mode` しかない設定は、ONを `CardsHudOn`、OFFを `CardsHudOff` として読み込む。HUD ON/OFFは同じカード表示の描画オプションであり、別の項目モデルや選択状態を持たない。

CardsとDetailsは同じ `LibraryGrid` Entityを使う。Coordinatorから渡す `visible` の順序、`BookId`、選択集合、検索・scope・sort、メタデータ、サムネイルStoreを共用する。クリック、複数選択、右クリックメニュー、開く操作は同じevent購読と親Coordinator経路へ返す。表示切替は再scanやsort更新を起こさず、現在のselectionとfilterを維持する。スクロール位置はモードの行レイアウトに合わせて可視先頭項目を概ね保つ。

Detailsは1項目を1行で描くVirtualListを使い、固定headerをスクロール領域の外へ置く。ファイル名の先頭には既存の種類アイコンだけを置き、cover／thumbnailは表示しない。列はName、Date modified、Type、Size、Reading stateで、Nameが残りの幅を使い、ほかの列幅は固定する。Reading stateは共通のカードHUD読書状態ラベル（未読、読書進捗または既読）を使う表示専用列で、sort actionを持たない。行高・描画用可視行・選択項目のrevealはDetails用のview geometryで計算する。ヘッダー操作は共通の `set_sort` 経路を呼び、ツールバーのソートキー・昇順／降順と同じ状態を更新する。Name、Date modified、Type、Sizeの4列だけがソート可能で、TypeはExtensionへ対応する。拡張子の比較は大文字・小文字を無視し、同じ拡張子内のファイル名順は自然昇順のまま保つ。PageCountはセッション互換性に残すが、ツールバーとDetailsの列見出しには出さない。

Detailsの可視行rangeは描画だけに使い、thumbnail用の可視range／先読みrangeを計算・管理せず、thumbnail display taskを要求しない。Detailsへ入るとカード表示のdisplay demandと未実行のdisplay requestを空にして、進行中requestの結果は既存のrequest／generation判定に委ねる。共有thumbnail cacheは保持し、Detailsから戻ったときは現在のカード可視rangeで既存のrequest経路を再開する。Page Mapとbackground artifact処理は独立した需要として継続する。Detailsの行はhover／pointer-move preview eventを発行しない。モード移行時は既存preview状態を停止し、詳細表示から動画・アニメーション・ページscrub requestを開始しない。

## スクロールと需要管理

CardsではVirtualListの実レイアウト後に得たviewportと現在のscroll offsetを、thumbnail表示の可視range／先読みrangeと需要へ反映する。Detailsでは同じ計測を描画行の範囲にだけ使い、thumbnail表示需要へ流用しない。初回表示、タブ切替、スクロール、Scrollbar操作、左pane／Windowのresizeで必要な計測とreconcileを進める。実寸法やscroll位置に変化がないときは余分な再計算を行わない。

Historyのwheel操作とScrollbar操作は、History Entityのイベント／notify観測経路から需要を更新する。要求キーとgenerationによる重複・旧要求の抑止を維持する。キャッシュがpaintを再利用している場合にも、スクロール位置やviewportの変化に応じた需要更新が止まらない構造とする。

Preview reconcile、Window Geometry、InputState同期、Grid／History需要、画像drop flushは、それぞれPresentation Update、Window bounds、状態変更、スクロール／viewport、Worker結果などの固有イベント経路で進める。render回数やcache再利用をこれらの副作用の駆動条件にしない。polling、固定wait、render起点の再描画ループを導入しない。

## 画像所有権と寿命

History Entityへ渡す画像は現在のvisible／prefetch範囲に限る。Historyの画像revisionは実際の画像map変更を表し、履歴の需要revision、要求generation、画像退役状態とは独立して扱う。

Thumbnail StoreとViewer Frame Storeが画像の所有権・退役を管理する。History Entityの入力やGPUI sceneがstoreに代わる所有者にならないようにし、画像の置換・削除・retain・rekey・History非表示化後も既存のArc参照確認、GPU drop、保留処理、retry、終了処理の順序を保つ。View Cacheを理由に画像予算や寿命管理を変更しない。

### Viewer静止画の生成要求と結果通知

Viewer CoordinatorはVisible 1枠、Future 1枠の要求状態を管理し、queued要求にはrequest IDと画像identityだけを保持する。実行中Workerは既存L2/SPAD ownerのsource Arcを共有し、完了後の未採用RenderImageもadopt/dropまで同じRAM予約を占める。要求はqueued/running/completed/cancelling/adopted/droppedを通り、各終端で自身のrequest IDだけを占有解除する。古い結果は新要求の枠を解除できない。

Worker完了は既存`background_spawn`と`WeakEntity::update`でCoordinatorへ通知する。Coordinatorはsession/open/document generation、page signature、content revision、現在の`DisplayRequirement`、max texture side、表示需要またはFutureの最新Planner候補を再検証してからL1 Frame Storeへ登録する。WorkerはL1/L2 Cacheや表示状態を変更しない。L1 History/Future hitは既存Arc<RenderImage>を即時返し、静止画L1 missだけが非同期要求になる。

Coordinatorの`PendingVisibleDisplay`は次の表示の最大2物理pageを揃える。現在の静止画の正当な所有者は`ViewerDisplaySnapshot`とし、適合する表示中Arcはrefreshで直接再利用する。左右確定後にHistory登録・Future昇格・hitのtouchを行い、L1/L2退避は表示画像の寿命を決めない。需要の変化では各pageの適合性を調べ、有効な反対側のholdを維持する。

Progress Rowの入力と目標ラベルは最新目標を追い、Canvasは確定snapshotを使う。Coordinatorは実行中の見開き1件にだけ確定前保持を割り当てる。有効な中間確定後は通常の退役順序で旧画像を解放し、次の解決をイベント内で開始する。

L1登録とAtlas warmup paintを分離する。現表示のCanvasを確定済みsnapshotから構成でき、retained本・viewport遷移・対象アニメーション・Visible upload retryで停止していない場合、最新表示への着地やplaceholder解除を待たず、適合するFutureをVisibleのpaint後に準備する。Future retryは既存の世代・画像ID・再試行契約に従う。paint通知はAtlas API呼び出し結果でありGPU実行完了ではない。

Coordinatorは適合するholdを確保した側だけ即時Decodeを論理退役させる。各側のrequest IDとinflightを同時に外し、後着の成功・エラー・取消は通常のownership gateで破棄する。実行中Workerに追加の取消命令は要求しない。


各静止pageの出力はmax texture side Sに対し`4 × S²` bytes以下、holdは最大2 pageかつ画像ID単位で`8 × S²` bytes以下とし、生成の256 MiB予約と独立させる。旧表示・retained表示・未確定画像・L1・Canvasは同じArcを参照できる。所有者から外れた画像は既存pending dropに渡し、他の所有者またはCanvas pinがあればGPU dropを延期する。Sprite Atlasはpaint/dropによるGPU割当・転送・再利用を担う。Animationは既存のUI生成と再生契約を維持する。

一時RAM予約は各生成の入力BGRA画素と同量の出力bufferを合算し、Viewer合計256 MiBを通常上限とする。単一のTexture上限内oversize画像は予約量にかかわらず単独実行し、出力ができないサイズや失敗結果は採用前に解放する。Visibleの需要が予算を押し出す場合、低優先Futureに協調cancelを要求し、8 MiB以下のcopy chunk境界でworker枠を返す。完成済みFutureをVisibleのために優先破棄するのは、Visible枠が空き、現在のRAM予約では開始できず、別identityの完成Futureだけを解放すると既存の通常または大画像排他条件で開始できる場合に限る。保持された完成結果は既存のFuture admissionで採用または破棄する。Viewer終了時は弱Entity更新に失敗した結果をWorker側でdropし、保持Arcとbufferを解放する。

`paint_image` / `drop_image`、Canvas pin、retained snapshot、Atlas upload、upload retry、pending drop flushはUI側の既存経路に残す。Future/History容量、Cache retention、Animation UI thread生成、Progress Rowの入力配信は変えない。Viewer終了時はrequestをcancelし、未採用結果とSPAD pending source Arcを解放する。

現在の表示需要に対する生成failure/reject/retry suppressionは、request占有の解除とは別に終端化する。Coordinatorは同一需要で利用可能なcached/alternate sourceを先に再解決し、SPAD Visible failureなら通常decode fallbackを優先する。それでも表示不能ならreason付きterminal errorをcurrent demandへ保存し、既存Viewer page error inputへ流してpending placeholderを永久に残さない。Future-only、stale、cancelled failureは表示errorにしない。新しいdemand keyまたはpage revisionでterminal errorを破棄する。

## 設計上の制約

- Entity分離とView Cacheを別の責務として扱い、Coordinatorに通常配置での無関係なrenderがあることだけを理由に境界を追加しない。
- キャッシュ境界の内外でレイアウト寸法、スクロール、overlay、focus、入力状態の所有者を明確にする。
- 描画入力の差分通知と、描画外で進む需要・Worker・画像寿命処理を独立させる。
- キャッシュ境界が保持する画像参照を、モデルや画像Storeの所有権と混同しない。
- Filter、Grid、Preview、Dialogs、Coordinator、Viewer Canvasのキャッシュ構成を変更するときは、それぞれの高さ、操作、需要、画像寿命契約を先に成立させる。
