# L1 / L2 Streaming Cache

非圧縮画素はBGRA8契約に従う。デコード入口・型・エンコード出口は [ImagePipeline.md](ImagePipeline.md) に定義する。本書はL1/L2のPolicy・Planner・Manager・Cacheの責務、容量・保持順序・退避規則を定義する。

## 実装対応

| 層 | メモリ | 概念 | 主な実装 |
|---|---|---|---|
| L2 | RAM | Policy | `SimpleStreamingCachePolicy` |
| L2 | RAM | Planner | `StreamingCachePlanner` |
| L2 | RAM | Manager | `ViewerWorkerManagerHandle`、`worker_manager_loop()` |
| L2 | RAM | Cache | `BgraPageCache` |
| L1 | RAM / UI thread | Warmup Planner | `plan_gpu_warmup()` |
| L1 | RAM / UI thread | Future | `L1FrameStore::warmup_frames` |
| L1 | RAM / UI thread | History | `L1FrameStore::history_frames` |
| GPU | VRAM | Texture residency and upload | GPUI Sprite Atlas、`paint_image()` / `drop_image()` |
| Viewer | RAM / background executor | Still-image RenderImage Coordinator / workers | `ImageGenerationCoordinator`、`render_image_shared_cancellable()` |

以降は、本文を簡潔にするため次のショートネームを使用する。

```text
SimpleStreamingCachePolicy → Policy
StreamingCachePlanner      → Planner
ViewerWorkerManagerHandle  → Manager
BgraPageCache              → Cache
plan_gpu_warmup()           → Warmup Planner
L1FrameStore::warmup_frames → Future
L1FrameStore::history_frames → History
ImageGenerationCoordinator → RenderImage generation Coordinator
```

---

## 概要

現在のキャッシュ構成は、

```text
L2
    RAM上のBGRA8 Cache
        ↓
L1
    アプリ管理のRenderImageキャッシュと、GPUIのSprite Atlas
```

の2層で構成される。

L2は、

```text
Policy
Planner
Manager
Cache
```

によって、表示候補ページのBGRA8をRAM上へ準備する。

L1は、

```text
Future
History
```

によって、表示前後に再利用する`RenderImage`を管理する。描画時のGPU TextureはSprite Atlasが準備する。

---

## 用語

```text
L1
    アプリ管理のRenderImageキャッシュと、GPUIのSprite Atlas

L2
    RAM上のBGRA8 Cache
```

L1は描画に直接利用できる最終キャッシュである。

L2はL1へTextureを供給する中間キャッシュである。

CPUデコード結果が直接表示に使われるinteractive経路は存在するが、
本書ではストリーミングキャッシュのL1 / L2構成を対象とする。

Visible spreadのAnimation stream requestは左右を分離し、既存の`interactive-even` / `interactive-odd` workerでside別に処理する。左右は独立してin-flight / refillでき、left/right barrierは設けない。初回display start synchronizationは別責務であり、左右の初回チャンクがdisplay commitまでに揃った場合だけ同一baselineを共有する。UI側の`RenderImage`生成とtexture uploadはUI threadで行う。Animation全体をUI thread外へ移すものではない。WebPは`WebpAnimFrameSource`（`webp-anim`）、GIFは`GifAnimFrameSource`（`zengif`）を使う。

### Viewer静止画の非同期RenderImage生成

Viewer Coordinatorは静止画の画像生成要求、要求ID、世代照合、L1登録、結果採用・破棄を所有する。共通生成Workerは `FrameData` のBGRA8、`max_texture_side`、取消フラグを受け取り、CPU上の`RenderImage`を構築して結果を返す。WorkerからDocument、L1/L2、SPAD、Window/App、表示状態を変更しない。処理はViewer Entityの既存`background_spawn` / `WeakEntity::update`イベント経路を使い、完了待ち・定期poll・render起点の通知を追加しない。

ViewerごとにVisible 1実行枠とFuture 1実行枠を設ける。Visibleは入力応答と現在表示の確定を優先し、別枠のFuture生成を待たない。同一画像はdocument session/open generation/document generation、page、`PageRenderSignatureKey`、content revision、`DisplayRequirement`適合、max texture sideで相関し、`nav_id`だけでは失効させない。Future生成中に同じ画像がVisibleになった場合は同じ要求をVisible優先へ引き継ぎ、二重生成しない。Visible需要のないFutureは、現在のPlanner候補が変われば未開始要求を置換し、実行中なら協調cancelする。

各ViewerのWorker一時RAM予約は合計256 MiBとする。入力画素byte数と同量の出力bufferを加えた2倍で保守的に予約し、`Arc::try_unwrap`によるmoveでは実使用量が小さくなる。キューは最大1件の最新Visible需要と1件の最新Future候補を識別情報だけで保持し、画素Arcを持たない。実行中はWorkerが既存L2/SPAD ownerと入力Arcを共有し、sourceの寿命は採用・破棄まで続く。通常予算内なら2実行枠を使う。予算を超える単一の有効画像も表示/補充を妨げないため、他の生成がないときに限り1件を排他的に実行する。その例外の予約上限は1静止ページの入力＋出力、すなわち実際の`max_texture_side`をSとした `8 × S²` bytes以下（BGRA8・1 frame/page）。より大きい画像が実装上のtexture上限内ならその実寸で同じ式を使い、texture上限超過は既存エラー経路で失敗する。別画像のVisible開始に必要な予約が通常RAM予算を超える場合、実行中のFutureに協調cancelを要求できる。borrowedコピーは8 MiB以下のchunk境界で取消を確認し、結果受領時に枠と予約を返す。完成Futureは、Visible枠が空いていて、その予約の解放でVisibleが通常または大画像排他条件を満たす場合だけ優先破棄する。

要求状態は`queued → running → completed → adopted / dropped`、および`running → cancelling → released`とする。開始・完了・失敗・cancel確認の占有はrequest IDごとに追跡する。古い結果は自分のrequest IDの枠だけを解放し、現在の表示需要・signature・revision・texture上限を再検証し、Visibleは表示確定前保持に採用する。Future-onlyは現在の候補順位と容量が許せばFutureに登録する。完了未採用の出力bufferもWorker予約内に数え、採用・破棄まで保持する。L1 hitは既存RenderImageを即時再利用し、L2 hit/new decodeの画素所有権は既存どおりmoveまたはcopyする。L2はBGRA8 Cacheのままで、L2 eviction後もWorkerが持つArcの参照期間だけ入力画素が残る点を予約に含める。見開きは各物理pageを順次要求し、片側hitを保持してmiss側を処理する。L1容量を超えるVisible画像も同じ表示所有権で保持する。

初回・移動・refreshは共通のVisible需要を解決する。現在の `ViewerDisplaySnapshot` に適合する静止画があれば同一RenderImage IDを使い、GPU cache hit相当とする。適合判定はsession/open/document generation、現在の表示位置と物理page、page revision、max texture side、signatureとDisplayRequirement、取得できるcontent revisionを照合する。L2からsourceが退避しても既知の画像identityは有効とし、異なるcontent revisionまたはより適合するsourceを観測した場合は再解決する。改善のための生成だけが失敗した場合は、適合する表示を維持する。content revisionを得られない画像は、ページrevisionと表示条件に加えて元BGRAの弱参照で同一性を照合する。利用できるcontent revisionは元BGRAと同じL2参照から取得する。過去のsnapshotは再訪用のcacheにしない。

`PendingVisibleDisplay`はHistory / Futureのresident entryでも新しい永続cacheでもない。生成Worker予約は入力BGRA＋出力bufferを計上し、完了画像の所有権をholdへ移した時点で対応requestの予約を解除する。holdの出力byte数は`RenderImage.id`単位で重複排除し、同じArcをHistoryやsnapshotが参照しても画素bufferを複製・二重加算しない。静止1 pageの出力は各`S=max_texture_side`に対して`4 × S²` bytes以下、2 page合計は`8 × S²` bytes以下とする。holdは最大2 page・このbyte上限で閉じ、Workerの256 MiB生成予約には含めない。従って表示保証用holdが次pageの生成予約を塞がない。History/Future予算・LRU・保持方針は変えず、既存entryが退避された場合はhold参照中の`pending_frame_drops`をpin扱いにする。

History/Future hitはpeekし、必要な生成結果と合わせて`PendingVisibleDisplay`で左右を確保する。需要変更時は対応する物理pageごとに適合性を評価し、片側だけの変更で有効な反対側を捨てない。左右が揃えばsnapshotへ移管し、その後に新規画像のHistory登録、Future昇格、History hitのtouchを行う。Historyの登録拒否やLRU退避は正常系であり、oversize・unkeyedの静止画も同じ表示所有権で保持する。refreshではページ移動の副作用を再実行しない。

Future completion後は当初の退避計画を実行せず、現行需要・候補順位・容量・History/Future状態から再計画する。現行候補に適合する結果を採用し、表示へ引き継げる既存結果は同じ実行枠で継続し、用途を失った出力は解放する。SPAD Readyも本移動後だけ同じ生成経路へ移し、SPAD/通常L2双方にseedしない。SPAD表示生成が失敗した場合はpending sourceを解除して既存通常decode fallbackへ進み、Futureのみの失敗は現在表示エラーにしない。

初回・移動・刷新で共通の需要解決処理を用いる。生成reject・Worker failure・source消失時は適合するsnapshot/L1または代替sourceを再解決する。既存の失敗抑止と通常decode fallbackで有限に進め、表示不能なら理由とpageを現在需要に記録して既存の表示エラー・retained表示契約へ接続する。終端で不要なholdを解放し、生成予約は結果のrequest ID単位で解放する。Future-only・stale・cancelledを表示エラーにせず、新しい需要は再試行できる。Worker結果・設定変更・既存animationイベントで進め、固定pollやrender起点の再要求を追加しない。

---

# L2：RAM BGRA8 Cache


`current` を入力直後に更新する最新目標、`requested_current` をDecodeとRenderImage生成が共有する実行中の表示位置、`ViewerDisplaySnapshot` を確定表示とする。同方向のFollowLatestで確定位置から最新目標への経路内にある実行中の見開きは継続し、待機は最新目標1件に集約する。L1完全hitは最新目標を即時解決できる。反転、Exact（端ジャンプやスライダー）、本・表示条件の変更では旧要求の所有権を失効させる。Decode結果は要求・見開き・寸法等を照合し、表示画像は既存の世代・署名・revision条件を満たしてから左右一体で確定する。中間確定や失敗後は最新目標を解決する。中間失敗を最新目標のエラーにせず、placeholderの条件とタイミングを維持する。

最新目標の物理見開きをFuture計画の基準とし、物理増加方向だけを選ぶ。現在表示と実行中の見開きを新規Future候補から除き、最新目標・実行中の見開きに使える既存Futureは現予算の内数として保護する。Ready画素は同一本・同一documentと実cache revisionで照合し、入力だけで変わるWorker計画世代と分離する。Ready入力と候補を開始直前および完了・L1採用時に再検証する。旧キューは新計画の選択候補である場合だけ開始し、完成済みの有効候補は現在の優先候補を妨げない空き容量があれば採用できる。需要変更、Ready更新、生成・取消の完了で再評価する。

即時Decodeの所有権と各物理ページの画像準備を分離する。Decode待ち中もL1、SPAD、適合L2 Readyと生成結果を側ごとに解決する。L2 Busyはmissにせず既存cache wakeで再評価する。即時Decodeをenqueueする時点でも物理ページごとにReady／Miss／Busy／Failedを判定し、Busy側だけを保留する。Miss側とFailed時は既存のDecode経路へ進む。表示fallbackで再確認してBusyだった場合も、cache write wakeを待つ需要として扱う。生成中の同じ側のDecode結果は既存groupに待避し、生成不成立時は代替に戻す。確定可能な静止画を確保した側のDecode所有権だけを外し、残る側を継続する。両側が揃い次第に表示を確定し、旧Decodeの結果で確定表示を変更しない。

## 画素形式と供給境界

L2 Ready / Cacheの非圧縮画素は、`DecodedImage` / `FrameData` が保証するBGRA8（Straight alpha、1画素4バイト）とする。Workerで正規化した後にL2へ渡し、Cache内ではRGBA/BGRAの色順変換を行わない。

識別子は `BgraPageCache`、`BgraCacheKey`、`TooLargeForBgBgra` とする。ユーザー設定キー `viewer_rgba_cache_max_mb` は既存設定の互換性のため保持する。cache key構造、`RenderSignature`、使用byte数、protected pages、admission / eviction、Too-Largeの判定と再補充は各責務の規則に従う。GPUへ渡す際は唯一所有するフレームをmoveし、共有中はGPUIのFrame所有bufferへ必要な1回のコピーを行う。詳細は [ImagePipeline.md](ImagePipeline.md) を参照する。

### Background L2 decode size

静止画のBackground L2は、既存Single要求と同じFull Equivalentの幅・高さで1物理ページをdecodeする。Single／Spread／AUTO、表紙Blank、右ページ、終端ページによって寸法を変えない。表示単位と優先順位は既存Policy／Plannerに従い、表示時の組合せ・縮小は既存GPU描画経路で扱う。既存の画質別デコード、Originalの原寸・安全制約、max texture、元画像を拡大しない規則、L2 byte budgetを維持するため、Full画像によって格納ページ数が減る場合がある。この規則はInteractive、L1 Future／History、SPADのdecode要求寸法を変更しない。Speedの通常JPEG／静止PNGは要求と別に生成targetを制限する（ImagePipeline.md）。

## Policy

Policyは、

```text
次に準備すべきページ順
```

を決定する。

出力はDesired Sequenceである。

Page MapありAUTOでは、表示 unit を起点にした順序を同じ出力形式で返す。
Single / Spread / Page Mapなしでは physical page Policy を使う。

入力は、

```text
current_page
total_pages
visible_pages
```

だけである。

Policyは、

```text
cache
inflight
worker
byte budget
```

の状態を持たない。

現在のDesired Sequenceは、

```text
visible
current
forward burst
backward 1ページ
```

を繰り返す。

前方を厚くしつつ、後方も完全には捨てない。

---

## Planner

Plannerは、

```text
Desired Sequence
Cache状態
inflight状態
too-large状態
visible / protected状態
worker capacity
byte budget
```

を入力として受け取る。

役割は、

```text
何を作るか
何を退避候補とするか
完了したBG結果を現在のCacheへ採用するか
```

を決定すること。

出力は、

```text
dispatch_pages
evict_candidates
stop_reason
completion_admission_plan
```

である。

Planner自身は、

```text
decode
worker dispatch
cache insert
cache eviction
```

を実行しない。

---

## Plannerの基本動作

### Cacheに空きがある場合

Desired Sequence上位から、

```text
cacheに存在しない
inflightではない
too-largeではない
visible / protectedではない
```

ページをdispatch候補にする。

---

### Cacheが満杯の場合

現在保持している退避可能ページの最低優先順位と比較する。

```text
現在のworst rankより高優先のmissing page
```

だけをdispatch候補にする。

順位改善にならない場合は、新規decodeを止める。

---

### BG完了時

BG開始後に Desired Sequence が変化している可能性がある。

完了 page を現在の順位で再評価する。

completed page より低優先の退避候補だけで
実容量を確保できる場合に admit する。

採用時の退避候補も Planner が決める。

順位改善にならない結果は Cache へ入れず破棄する。

drop は Too-Large や decode failure ではない。

---

## Manager

Managerは、

```text
Policy
Planner
BG Worker
Cache
```

を接続する。

役割は、

```text
snapshot受領
cache上限反映
plan作成
completion admission plan取得
worker dispatch
result回収
stale判定
cache反映
admit/dropの実行
admit/dropのどちらでも再補充へ進む
再補充
```

である。

ManagerはPlannerの結果を実行する。

Manager内で別の優先順位を再計算しない。

現在本の実効画質が変わったUpdateでは、新しい条件の計画・結果採用より前に、Cache内の画質不一致BGRA entryをまとめて無効化する。同画質Updateでは実行せず、通常evictionとも区別する。無効化後も同じCacheの上限を保ち、entryを除去した場合だけmutation revisionを更新する。

---

## Cache

Cacheは、

```text
表示候補ページのBGRA8
```

をRAM上に保持する。

役割は、

```text
保持
検索
挿入
退避
容量管理
```

である。

Cache自身はDesired Sequenceを知らない。

優先順位やdispatch方針を決定しない。
completion admission の採否もしない。

---

## Protected Pages

現在の実装では、

```text
visible pages
```

をprotectedとして扱う。

protected pageは、

```text
Plannerによる退避
cache上限変更時の退避
completion admission での退避候補
```

から保護される。

---

## Too-Large Pages

BGRA8がL2へ収まらないページ、またはinsert後に保持されなかったページは、

```text
TooLargeForBgBgra
InsertDidNotSurvive
```

として記録される。

これらは同一条件で繰り返しdispatchしない。

interactive表示経路は別であり、表示不能を意味しない。

completion admission のdropは別扱いであり、`TooLargeForBgBgra` には記録しない。

---

# L1：RenderImageとSprite Atlas

## 概要

L1は表示再利用用の`RenderImage`を保持する。GPU Textureの割当・再利用は描画時にGPUIのSprite Atlasが管理する。

責務を二つに分ける。

```text
Future
    未来ページ

History
    表示済みページ
```

両者は同じ`RenderImage`を再利用できる。

---

## Warmup Planner

Warmup Plannerは、

```text
L2のready entry
現在のFuture
History
未来ページの表示要件
L1容量
```

未来ページの表示要件は、既存L1 Textureの保持・適合判定に使う。
L2 Ready entry は、新規upload候補の生成にだけ使う。

を入力として受け取る。

役割は、

```text
何をL1へuploadするか
何をstaleとして退避するか
何を順位改善で置換するか
```

を決定すること。

出力は、

```text
stale_evict_candidates
replacement_evict_candidates
upload_candidate
```

である。

一度のplanで選ぶuploadは最大1件である。

実際のTexture生成はPlannerでは行わない。

---

## Future

Futureは、

```text
現在表示より先のページ
```

を保持する未来専用GPU L1である。

L2は、新規TextureをL1へuploadする際のBGRA8供給元である。
一度L1へuploadされたTextureは、対応するBGRA8がL2からevictされても、
それだけを理由に直ちに削除しない。
L1 Textureの寿命は、Desired Future / History、現在の表示要件、
L1容量、およびL1内の優先順位によって決定する。

基本動作は、

```text
空きがある間は近い未来ページを追加
満杯時は遠い保持ページより近い候補だけを置換
```

である。

毎frame、理想集合への完全同期は行わない。

現在表示より過去になったentryや、表示条件に合わなくなったentryはstaleとして退避する。

---

## History

Historyは、

```text
表示に使用されたGPU Texture
```

を保持する履歴側GPU L1である。

HistoryもL2 Readyの有無で寿命を決めない。
History容量、LRU、表示要件で管理する。

役割は、

```text
戻る操作での再利用
同一ページの再表示
見開き片側の部分再利用
表示条件を満たすTextureの検索
```

である。

LRUで容量を管理する。

---

## WarmupからHistoryへの昇格

FutureのTextureが実際の表示に採用された場合、

```text
Future
    ↓ promote
History
```

へ移動する。

同じTextureを再uploadしない。

これにより、

```text
未来として準備
→ 表示に使用
→ 履歴として保持
```

というライフサイクルになる。

---

## Textureの適合判定

L1はページ番号だけでは判定しない。

```text
page
render signature
required display size
quality
max texture size
```

を考慮し、

```text
Exact
Suitable
Miss
```

を判定する。

小さすぎるTextureは再利用しない。

---

# 全体データフロー

```text
current / visible state
        ↓
Policy
        ↓
Desired Sequence
        ↓
Planner
        ↓
dispatch_pages / evict_candidates / completion_admission_plan
        ↓
Manager
        ↓
BG Worker
        ↓ completion
Planner completion admission
        ↓
Manager
        ↓
L2 Cache / drop
        ↓
Warmup Planner
        ↓
Future
        ↓ display commit
History
        ↓
画面表示 / 再利用
```

---

# 責務境界

L2からL1 Futureへ渡す非圧縮画素もBGRA8とする。GPU向けの`RenderImage`にはBGRAを渡し、表示直前の色順交換は行わない。GPU Textureの保持、FutureからHistoryへの昇格、L1に残るTextureの寿命はL1の責務である。

## Policyは優先順位を決める

```text
何が重要か
```

を決める。

---

## Plannerは計画を決める

```text
何を作るか
何を退避候補とするか
完了したBG結果を採用するか
```

を決める。

---

## Managerは実行する

```text
いつworkerへ流すか
結果をいつcacheへ反映するか
completion admission plan をどう実行するか
```

を担当する。

---

## CacheはRAM上で保持する

```text
何を持っているか
```

を管理する。

---

## Warmup PlannerはL1準備を計画する

```text
どの未来ページをL1へ上げるか
```

を決める。

---

## Futureは未来を保持する

```text
これから表示するTexture
```

を管理する。

---

## Historyは過去を保持する

```text
すでに表示したTexture
```

を管理する。

---

# 現在の設計原則

```text
Policyはcacheを知らない
Plannerはdecodeしない
Managerは優先順位を再定義しない
Managerは完了結果の優先順位を独自判断しない
Cacheは方針を決めない
Cacheは完了結果の採用方針を持たない
L1 Warmupは未来だけを扱う
Historyは表示済みだけを扱う
```

L2側とL1側は、

```text
L2
```

を境界として接続する。

GPU L1はL2を供給元とするが、L2側のPolicyやPlannerへL1固有責務を持ち込まない。

---

# 結論

現在のキャッシュ構成は、

```text
L2
Policy
↓
Planner
↓
Manager
↓
Cache

L1
Warmup Planner
↓
Future
↓
History
```

の責務分離によって構成される。

L2は、

```text
表示候補ページのBGRA8をRAM上へ準備する
```

ことを担当する。

L1は、

```text
未来TextureをVRAM上へ準備し
表示後は履歴として再利用する
```

ことを担当する。

L1とL2は上下関係ではあるが、同じ方針を重複して持たない。

```text
L2
    どのBGRA8を準備するか

L1
    どのTextureを保持するか
```

をそれぞれ独立して決定する。

アルゴリズム変更は、このL1 / L2境界と各責務境界を越えないことを原則とする。

## 恒久キャッシュ観測パネル（Viewer）

Debugビルドで `RUST_LOG=cbz_viewer=debug` または `RUST_LOG=cbz_viewer=trace` を明示すると Viewer で L1 Future / L1 History / L2 RAM / SPAD Prev / SPAD Next の観測パネルを表示する。それ以外およびReleaseビルドでは非表示とし、追加の更新 Task・通知を発生させない。L1 はアプリ管理の容量見積りであり実 VRAM 使用量ではない。L2 の世代・対象本・取得失敗、SPAD の対象有無・処理状態を区別する。初期位置は左端から8px、Toolbar下端から8pxとし、タイトルのドラッグで Viewer 内を移動できる。位置は永続化しない。

観測専用の独立 Entity が既存管理値を参照し、ON 時のみ 250ms 間隔で snapshot を取得する。表示値が変化した場合のみ当該 Entity に notify し、Window 終了時には Task を破棄する。キャッシュ予算・補充・eviction・dispatch・Worker の挙動を変更しない。

観測機能はDebug専用の表示機能として、環境変数、描画 Entity、状態取得 API、更新 Task、描画接続から構成する。
