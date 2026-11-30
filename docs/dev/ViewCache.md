# GPUI Entity と View Cache

本書はViewerとLibraryの表示責務、View Cacheの適用範囲、入力・レイアウト・画像寿命に関する設計契約を定義する。キャッシュ構成やEntity間の責務を変更するときは、描画結果だけでなくイベントと描画外の処理も確認する。

## 概要

Entity分離は、状態と表示責務を子Entityへ分け、親との間を入力とイベントで接続する設計である。Coordinatorはデータや非同期処理を所有し、子Entityは渡された入力を描画して操作を親へ通知する。Entityを分けても、親の無関係な更新で子のrenderが起きることはある。

View Cacheは、GPUIがViewのlayout／paint結果を再利用する最適化であり、状態や処理の所有権を分ける仕組みではない。入力差分だけでなく、Entity内状態、操作状態、寸法、テーマなど、表示に影響する変化をキャッシュ境界へ伝える必要がある。

## 構成と責務

| 構成 | 主な責務 |
|---|---|
| Viewer Coordinator | Document、ページ処理、Worker／IPC、Frame Store、画像のpin／drop順序、表示Entity向け入力を管理する。 |
| Library Coordinator | 蔵書・履歴データ、Worker／IPC、ファイル操作、世代・要求、サムネイルStore、表示入力、Grid／History需要を管理する。 |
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
| Library | Grid、Preview、Dialogs、Coordinator | なし | 既存の親子更新、画像寿命、需要、modal状態の境界を維持する。 |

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

## スクロールと需要管理

VirtualListの実レイアウト後に得たviewportと現在のscroll offsetを、一覧の可視範囲およびサムネイル需要へ反映する。初回表示、タブ切替、スクロール、Scrollbar操作、左pane／Windowのresizeで必要な計測とreconcileを進める。実寸法やscroll位置に変化がないときは余分な再計算を行わない。

Historyのwheel操作とScrollbar操作は、History Entityのイベント／notify観測経路から需要を更新する。要求キーとgenerationによる重複・旧要求の抑止を維持する。キャッシュがpaintを再利用している場合にも、スクロール位置やviewportの変化に応じた需要更新が止まらない構造とする。

Preview reconcile、Window Geometry、InputState同期、Grid／History需要、画像drop flushは、それぞれPresentation Update、Window bounds、状態変更、スクロール／viewport、Worker結果などの固有イベント経路で進める。render回数やcache再利用をこれらの副作用の駆動条件にしない。polling、固定wait、render起点の再描画ループを導入しない。

## 画像所有権と寿命

History Entityへ渡す画像は現在のvisible／prefetch範囲に限る。Historyの画像revisionは実際の画像map変更を表し、履歴の需要revision、要求generation、画像退役状態とは独立して扱う。

Thumbnail StoreとViewer Frame Storeが画像の所有権・退役を管理する。History Entityの入力やGPUI sceneがstoreに代わる所有者にならないようにし、画像の置換・削除・retain・rekey・History非表示化後も既存のArc参照確認、GPU drop、保留処理、retry、終了処理の順序を保つ。View Cacheを理由に画像予算や寿命管理を変更しない。

## 設計上の制約

- Entity分離とView Cacheを別の責務として扱い、Coordinatorに通常配置での無関係なrenderがあることだけを理由に境界を追加しない。
- キャッシュ境界の内外でレイアウト寸法、スクロール、overlay、focus、入力状態の所有者を明確にする。
- 描画入力の差分通知と、描画外で進む需要・Worker・画像寿命処理を独立させる。
- キャッシュ境界が保持する画像参照を、モデルや画像Storeの所有権と混同しない。
- Filter、Grid、Preview、Dialogs、Coordinator、Viewer Canvasのキャッシュ構成を変更するときは、それぞれの高さ、操作、需要、画像寿命契約を先に成立させる。
