# Page Map

本書はPage Mapのデータ契約、形式別の生成方式、保存・無効化、Viewerでの利用条件を定義する。サムネイルの生成・配送・並列制御は [thumbnail_page_map_design.md](thumbnail_page_map_design.md) に従う。

## 概要

Page Mapは、本の全ページについて画像形式と論理寸法を保持するメタデータである。Viewerはこの情報をAUTO見開き、進捗表示、Streaming計画および隣接本のレイアウト判定に利用する。

Page Mapは読書の必須条件ではない。生成できない場合も、本が読み取り可能であれば通常の読書経路を利用する。画像本体、デコード済み画素、サムネイル、GPU Textureは保持しない。

## 構成と責務

| 構成 | 主な責務 |
|---|---|
| BookPageMap / PageDescriptor | SourceRevisionと読書順に並んだ全ページの画像形式・論理寸法を保持する。 |
| BookReader | 対象ページの列挙、読書順、コンテナ内の画像取得を担当する。 |
| Metadata Probe | 画像データから形式、寸法、Orientationを取得する。表示用画素は生成しない。 |
| FAST / SLOW Builder | 形式別の取得方式で全ページのdescriptorを構成する。 |
| PageMapCoordinator | Library側の生成・補完要求、重複抑止、世代検証、保存、完了通知を担当する。 |
| PageMapDiskCache | BookIdとSourceRevisionに対応するPage Mapを永続化し、有効性を検証する。 |
| Viewer Bootstrap | 本を開く時点でPage Mapの利用可否を確定する。 |

ThumbnailとPage Mapは独立したartifactであり、生成結果・恒久失敗・保存条件をそれぞれ管理する。

## データ契約と読書順

`BookPageMap`は`SourceRevision`と`Vec<PageDescriptor>`を保持する。各descriptorは`PageFormat`、`width`、`height`で構成する。配列indexが物理ページ番号に対応し、表示順はBookReaderと一致する。見開きの組合せ、読み方向、表紙Blank、表示画質はPage Mapに保存しない。

寸法は正の論理幅・高さとし、対応するOrientationによる90度・270度相当の回転では幅と高さを交換する。Animated WebPやGIFは個別フレームではなく全体Canvasの寸法を扱う。

| コンテナ | ページ順 | 生成方式 |
|---|---|---|
| ZIP / CBZ | Readerの画像natural sort順 | FAST、必要に応じてSLOW |
| RAR / CBR | 画像natural sort順（同順位はentry index順） | Library FAST、Viewer起動時FAST。RequiresCompleteはLibraryのみSLOW |
| 7z / CB7 | 画像natural sort順（同順位はentry index順） | Library FAST / SLOW、Viewer起動時FAST。RequiresCompleteはLibraryのみSLOW |
| FolderBook | FolderImageReaderの画像順 | FAST、必要に応じてSLOW |
| EPUB画像本 | container.xml → OPF manifest / spine → XHTML内の画像参照順 | FAST、必要に応じてSLOW |

EPUB画像本はZIPコンテナのファイル名順を読書順として扱わない。`META-INF/encryption.xml`を含むEPUBは非対応とする。

## FASTとSLOW

FASTは、全ページのdescriptorを軽量metadata取得経路で確定する処理である。コンテナの全データを読まないことや、全ページの読み取りが一定時間以内に終わることを保証するものではない。SLOWは、画像entry全体の読み取り・展開と通常metadata取得を許容する補完経路である。いずれも読書用のデコード済み画素を保存しない。

| 結果 | 契約 |
|---|---|
| Ready | 全ページのdescriptorが確定した状態。完全なPage Mapとして利用・保存できる。 |
| RequiresComplete / SlowRequired | FASTで確定できない。部分結果は使用せず、SLOWを許可する呼び出し元で補完する。 |
| Failed | 構造・読み取り・metadata取得等の失敗。部分結果は使用しない。 |

FASTの対象はJPEG、PNG、WebP、静止JPEG XLとする。AVIF、BMP、TIFF、GIF等は通常metadata取得を利用する。表示対応形式とFAST対応形式は区別する。

## 形式別の生成契約

ZIP / CBZは中央ディレクトリから対象entryを取得する。Storedでは必要範囲を直接参照し、Deflateでは必要なmetadataが確定するまで順次展開する。軽量読み取りには1 MiBの上限を設ける。JPEGのヘッダー上限超過またはInvalidHeaderでは、そのentryだけを全量取得して通常metadata解析へfallbackできる。全ページが確定すればReadyとなる。

JPEG XLは裸のcodestreamとcontainerの両方を`jxl 0.8.0`の段階的なBasicInfo解析で扱う。ZIP / CBZのStoredでは4 KiB単位でヘッダーをprobeし、Deflateでは既存のchunk展開からprobeへ順次渡す。decoder既定のOrientation調整後の寸法が確定した時点で止め、画素デコードへ進まない。BasicInfoが1 MiB以内に確定しない場合はHeaderLimit、途中で終わった破損ヘッダーはInvalidHeaderとし、部分Page MapをReadyにしない。Animated JPEG XLはこのFAST・表示範囲から除外する。

WebPはRIFFのVP8 / VP8L / VP8Xから寸法を取得する。VP8XはCanvas寸法を使い、EXIFフラグがある場合はEXIFチャンクを調べてOrientationを反映する。ZIPのWebP probeでInvalid、NeedMore、上限超過となった場合は本単位のSLOWへ委譲する。ZIP構造・ローカルヘッダー・Deflate読み取りの失敗をprobeのfallback理由で隠さない。

FolderBookはReaderの読書順で画像データを取得し、JPEGにはTurboJPEGのヘッダー解析、PNG / WebP / JPEG XLには軽量probeを使用する。全ページを確定できなければRequiresCompleteとなる。EPUBは別の対応一覧に従い、JPEG / PNG / GIF / WebP / 静止JPEG XLを画像本として扱う。SLOWは画像の実体に基づき形式・寸法を判定する。

RAR / CBR のFASTはLibraryとViewer起動時で同じbuilderを使う。非solid・非暗号化・単一volumeでは、stored画像をmemberの先頭から直接読み、圧縮RAR5 family画像はstreaming readerでJPEG / PNG / WebPの論理寸法が確定した時点でreaderを破棄する。圧縮RAR4、暗号化・solid・multipart、FAST対象外画像、1 MiB上限内に確定できない画像は本単位でRequiresCompleteとし、部分descriptorを破棄する。Libraryは既存SLOWへ委譲するが、ViewerはUnavailableとして通常読書へ進み、SLOWも終端失敗保存も行わない。streaming readerはbuffered decode limitを0、decode workerを0、thread数を1にし、dictionaryを64 MiB、reader workspaceを72 MiBに制限する。rars 0.13.2はRAR5とRAR7を同じ`Rar50Plus` familyとして公開し、正確なarchive versionを識別するAPIを持たないため、圧縮FASTはこのfamilyを対象にする。RAR7を除外するにはrars側のversion APIが必要である。

RAR FASTは画像本文の完全性検査を目的としない。FAST中の読み取り・展開エラー、JPEG / PNGのinvalid header、archive構造の破損はFailedとして保持し、SLOWへ置き換えない。SLOWは画像entryをcallbackにより全量受信し、軽量metadata取得を優先する。確定できない場合は通常metadata取得を使用する。archive順に一度だけ逐次展開し、solid entryの先行範囲も一回のdecoder traversalで処理する。画像bytesはmetadata確定後に破棄する。Page Mapの読書順は画像名のnatural sort順とし、同順位はarchive index順とする。

7z / CB7 は `sevenz-turbo 0.31.4` を使う。FASTは非solid書庫のJPEG / PNG / WebPだけを対象にし、各画像の先頭を4 KiB単位で読み、寸法が確定した時点でBlockDecoderのcallbackを止める。未読の圧縮データや残りの書庫をFASTのために全展開しない。solid書庫、ほかの画像形式、1 MiBの画像ヘッダー上限内に確定できない画像は本単位でRequiresCompleteとし、途中までのdescriptorを破棄する。FASTは画像entry全体のCRC検査ではない。

7zのreaderはdecoder memory budget 72 MiB、end header 64 MiB、展開header 64 MiB、書庫全体の宣言展開量16 GiB、画像entry 1件あたり256 MiB、1 threadに制限する。72 MiBはsevenz-turboのdecoder memoryとheader parsingに対するbudgetであり、allocator slack等を含むプロセス全体の上限ではない。RARの64 MiB dictionary上限や72 MiB reader workspaceとは対象と意味が異なる。SLOWは画像と非画像をentry順に一度だけ展開し、非画像はsinkへ流す。画像は1件ずつ保持してmetadataを取得した後に破棄し、最後にnatural sortする。全entryを読み切ってCRC・サイズを検証し、途中で失敗したPage Mapは保存しない。通常ページ取得ではentry全体を読み、solid書庫では対象entryより前を同じblock decoderで順次展開する。decoderが対象entryのCRC検証に残りのblockを必要とする場合は、その範囲も読み切る。solid書庫の各ページ取得はblock先頭から再展開するため、初期実装ではランダム移動の性能制約がある。

有効なPage Map cacheはViewer起動時に優先する。cache missで生成が許可される場合だけFASTを実行し、Readyはsource revisionを検証して保存後にMappedとする。RequiresCompleteはUnavailableとして閲覧を優先し、ViewerでSLOWや恒久失敗記録を行わない。LibraryのSLOWは維持する。SPADは隣接7z / CB7の既存Page Mapを読み取り専用で参照し、新規生成しない。7zページ削除・再構築は既存transactionを通じてCBZを作り、7z形式へは書き戻さない。

## Libraryの生成・補完

Libraryは通常のサムネイル処理と連携してPage Map cacheを参照し、必要なFAST生成またはSLOW要求を扱う。PageMapCoordinatorが完全な結果を保存し、SLOWはサムネイルのGlobal並列枠とは独立した1枠で処理する。RAR SLOWはarchive内で逐次展開する。

SLOWの予約はBookId、SourceRevision、要求generation、artifact generation、book artifact generationに基づいて重複を抑止する。保存・完了通知には現在の世代とsourceの有効性を要求し、削除・変更・cache clear等によって無効になった結果を採用しない。

Page Mapの恒久失敗はArtifactKind::PageMapとして管理する。同じrevisionの恒久失敗を無期限に再試行せず、source revisionの変化やartifactの無効化を生成判定へ反映する。サムネイル失敗とは独立させ、Page Mapの失敗だけで読書を禁止しない。

## Viewerの利用契約

本を開くbootstrapでMappedまたはUnavailableを決める。有効な保存済みPage Mapを優先し、EPUBではReaderを開いてページ数の一致も確認する。`map_make_skip`や同一revisionのPage Map恒久失敗cacheはcache miss時の生成を抑止する。

| コンテナ | cache miss時のbootstrap |
|---|---|
| ZIP / CBZ | FASTを試行。ReadyならMapped、それ以外はUnavailable。 |
| RAR / CBR | FASTを試行。Readyならrevision検証後に保存してMapped、RequiresCompleteならUnavailable。Failedはrevisionが一致する場合に終端失敗を保存してUnavailable。Viewerで同期SLOWを行わない。 |
| 7z / CB7 | cache miss時にFASTを試行。Readyならrevision検証後に保存してMapped、RequiresCompleteならUnavailable。Failedは既存契約に従い、ViewerでSLOWを行わない。 |
| FolderBook | FASTを試行。RequiresCompleteの場合のみ同期SLOWを許可する。 |
| EPUB画像本 | 読書順を確定してFASTを試行。RequiresCompleteならUnavailable。 |

FolderBookの同期SLOWは読書開始前のbootstrapに限定する。RAR / CBRのViewer FASTも読書開始前のbootstrap時だけ行う。読書開始後はPage Mapの有無を変更せず、Libraryでの後続生成結果を読書中のレイアウトへ反映しない。Page Mapがない場合は通常の物理ページ処理を利用する。SPADは隣接本の保存済みPage Mapを読み取り専用で参照し、新規生成しない。

ページ削除後に同じViewerで再開するCBZは例外として、保存済みPage Mapを使わず新しいCBZからFASTを実行する。古いPage Mapやfailure cacheへのfallback、およびSLOW生成を行わない。新しいFAST Page Mapを確定できない場合、archiveのcommitは維持したままViewerを開き直せない結果として扱う。

## 保存と無効化

Page MapはBookIdとSourceRevisionをキーとして`.pmap`に保存する。ファイル本のrevisionはサイズと更新時刻、FolderBookはサイズ0とディレクトリの更新時刻を使用する。Unknown revisionは永続化しない。

バイナリ形式はschema REV 1とし、52 byteのヘッダーとページごとの16 byteレコードで構成する。読み取り時はmagic、schema、record size、page count、revision、flags、予約領域、全体長、形式ID、正の寸法を検証する。不一致・破損はcache missとして扱う。保存には一時ファイルを用いたatomic writeを使用する。

source revisionの変化、削除、名前変更、cache clearに応じてartifactを無効化・削除・移動する。cache利用不能時も読書経路は維持する。SPADの読み取り専用lookupではcacheの修復や削除を行わない。

アーカイブ再構築では、更新時刻とサイズが元本と一致しても同じrevisionとはみなさない。Libraryは旧・新BookIdのartifact generationを進め、共通書き込みgateの下で画像cache、Page Map、Thumbnail、失敗cacheを削除する。これにより、等しいpath・mtime・sizeでのcache key衝突と、無効化前に始まったjobによる古いartifactの再保存を防ぐ。

## 設計上の制約

- 部分Page Mapを公開せず、全descriptorの順序と論理寸法をBookReaderに一致させる。
- FASTとSLOWの境界はmetadata取得の契約に基づき、軽量解析が不確かな場合に誤った寸法を採用しない。
- Page Map生成をサムネイル復旧や画像cacheの責務と混同しない。
- Viewerの読書開始後にPage Map利用可否を変更しない。FolderBookの同期SLOW例外を他形式へ一般化しない。
- Page Mapの失敗やcache利用不能を、本そのものの読み取り可否と混同しない。
