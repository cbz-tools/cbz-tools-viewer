# GPUI Image Pipeline: BGRA8

## 実装対応

| 境界 | 現行の実装 | BGRA8の責務 |
|---|---|---|
| Decode / Frame | `src/infra/image/decode.rs` の `DecodedImage` / `FrameData` | デコード済みの非圧縮画素をBGRA8で受け渡す |
| Orientation | `src/infra/image/orientation.rs` | BGRA8の4バイト画素を並べ替え、色順は変えない |
| Resize | `fast_image_resize` の `PixelType::U8x4` | BGRA8の4チャネルを維持し、resize前後で再スワップしない |
| CMYK/YCCK JPEG | `src/infra/image/wic.rs` | WICのBGRA出力をそのまま使用する |
| Thumbnail / Preview | `src/infra/worker/thumb_worker.rs` とPreview経路 | RAM上のBGRA8とディスクWebPの色順を明示的に分離する |
| L2 | `src/infra/cache/viewer_bgra.rs` | BGRA8のCPUページを保持し、既存のadmission / evictionを維持する |
| SPAD | `SpadReadyPage` / `FrameData` | BGRA8のReadyを保持して本移動後にL1へ渡す |
| GPUI | `src/gpui_port/window/image_render.rs` の `gpui_frame()` / `RenderImage` | BGRA8を受け取り、R/B交換せず描画用画像を構築する |

本書は、GPUIの画像パイプラインで扱う非圧縮画素の契約と実装境界を定義する。

静止WebPの特徴判定・BGRAデコードとThumbnail WebPのquality 80エンコードは、Viewer直接依存の`libwebp-sys 0.14.4`が提供するlibwebp 1.6.0を使う。`webp-anim`も同じ`libwebp-sys 0.14.4`を使い、WebPのネイティブ実装を一つにそろえる。圧縮キャッシュ形式とアニメーション用BGRA decoder APIは維持する。

JPEG XLはPure Rustの`jxl 0.8.0`で静止画をデコードする。JPEG XL専用Workerは設けず既存Worker内で逐次処理し、BGRA8・straight alphaで既存の画質別resizeとcacheへ渡す。BasicInfoで検証した寸法から原寸BGRA展開量をchecked arithmeticで求め、256 MiBを超える入力は割り当て前に拒否する。128 MiBを超える展開だけが共有permitを取り、permitを保持して復号・resizeする。通常ページのWorker間並行性は制限しない。Originalの128 MiB最終出力上限は、この原寸展開予算とは別に適用する。JPEG XLアニメーションは対象外。

---

## 目的と対象

GPUIの `RenderImage` に必要なBGRA8を、デコード済み画像・Worker結果・非圧縮RAMキャッシュの共通契約にする。

非圧縮画素はデコード境界でBGRA8へ正規化し、表示やキャッシュ間の受け渡しでは色順を変換しない。RGB順序の暗黙的な混在、二重スワップ、不要なピクセル複製を作らない。

対象はViewerのページ画像、アニメーション、Libraryサムネイル、Preview、動画の代表フレーム・Preview、L2、SPAD、GPU warmupおよびL1への受け渡しである。圧縮済みの本・ページ・サムネイルのファイル形式は対象外である。

静止PNGのViewer表示では、Speed／Balancedかつ既存の1/2事前縮小条件を満たす入力に限り、`png` の行デコードでBGRA変換と事前縮小を一体化する。それ以外の静止PNGは既存の `image::load_from_memory()` 経路を使う。APNGは従来の `image` PNGアニメーション経路を維持する。本書はGPUテクスチャの部分更新と動画再生のレンダリング方式を対象としない。

---

## 非圧縮ピクセル契約

`DecodedImage` の内部ピクセルは次の形式だけを許可する。

```text
channel order    B, G, R, A（1画素4バイト）
layout           row-major / tightly packed
row stride       width * 4
buffer size      width * height * 4（checked arithmetic）
alpha            Straight / unpremultiplied
color handling   既存の色管理・画質処理を維持する
```

幅・高さとbuffer lengthを照合し、stride・バイト長の乗算はoverflowを検出する。ピクセル形式は `FrameData.image` にも同じ契約を適用し、静止画とアニメーションで変えない。

`DecodedImage` は `width`、`height`、`pixels` を保持する。`pixels` はBGRA8専用のnewtype `Bgra8Pixels` とし、型と生成関数で色順を明示する。

- `Bgra8Pixels::from_bgra`：BGRA8出力が保証されたデコーダーから所有権を受け取り、4バイト画素長を検証する。
- `Bgra8Pixels::from_rgba`：RGBA8出力に対し、所有buffer内でR/Bを1回交換してBGRA8にする。
- `as_slice` / `into_vec`：既存処理へ参照・所有権を渡す。複製した `Bgra8Pixels` は内部の `Arc<Vec<u8>>` を共有し、変更はcopy-on-writeとする。
- 型の生成経路は限定する。意味が不明な `Vec<u8>` からの暗黙 `From` 変換は設けない。

newtypeは**色順の出所と境界を保証するための型**であり、4チャネルの意味を自動判定する機能ではない。FFIやDecoderの出力形式はBGRA8契約と一致していることを条件とする。

`DecodedImage` の全生成元と全利用先はBGRA8契約にそろえる。RGBAで出力されるデコーダーでは、デコード境界の1回の正規化でBGRA8にする。`FrameData` のduration / 静止画delayとViewerの再生制御はこの色順契約の対象外であり、変更しない。

---

## デコードから表示まで

```text
compressed input
       ↓
format-specific decoder（RGBA / BGRA / other）
       ↓ 形式ごとの境界でBGRA8を確定
DecodedImage / FrameData（BGRA8）
       ↓ Orientation / Resize（BGRA8のまま）
Worker result / Interactive / L2 / SPAD（BGRA8）
       ↓ GPU warmup / L1登録 / Viewer表示
GPUI RenderImage（BGRA8、追加のR/B交換なし）
```

現行の変換回数は、BGRA直接出力が可能な経路では0回、RGBAしか取得できない経路ではデコード境界の1回である。「BGRA形式を指定できる」ことと「デコーダー内部でも変換がゼロである」ことは区別する。GPUI登録のたびに行うRGBA→BGRA変換はない。

表示時の `gpui_frame()` はBGRA8を前提とし、`pixel.swap(0, 2)` による変換を行わない。`image::RgbaImage` をGPUI `Frame` の格納容器として使う場合、**中のバイト列はBGRA8であり、色演算に使わない**ことを境界で明示する。`RenderImage` の内部GPU upload/キャッシュの構造は変更しない。

---

## 形式別の入力境界

| 入力形式 | BGRA8への経路 | 維持するもの |
|---|---|---|
| JPEG（通常） | `turbojpeg::PixelFormat::BGRA` の直接出力 | DCT縮小、品質・Orientation方針 |
| CMYK/YCCK JPEG | WIC `GUID_WICPixelFormat32bppBGRA` の直接出力 | Windows WIC fallbackと失敗条件 |
| WebP静止画 | `libwebp-sys 0.14.4::WebPDecodeBGRAInto` から直接出力。特徴判定も同じlibwebpで行う | 透明度、Orientation、静止判定 |
| WebPアニメ | `webp_anim::BgraAnimationDecoder` の `BgraAnimationFrame::bgra` を使用 | 合成済みフルキャンバス、duration、loop、reset |
| GIF（静止・アニメ） | `zengif` のcomposited RGBA画素をBGRA順で最終bufferへ生成 | 合成フレーム、alpha、duration、再生 |
| 静止PNG | Speed／Balancedで適用可能な場合は `png` 行デコードからhalf-size BGRAを直接生成。それ以外は `image` 0.25系でRGBA8化して境界で1回変換 | 画質別target・Orientation・alpha・事前縮小条件 |
| JPEG XL静止画 | Pure Rust `jxl 0.8.0` のBGRA8出力。デフォルトOrientationを適用した寸法・画素を受け取る | straight alpha、グレー、single-frame。既存4画質のresize・キャッシュ。内部parallel runnerなし。出力ICC profileはGPUIへ伝播しない |
| APNG | `image` 0.25系のPNG animation decoderからフレームを取得し、RGBA出力を境界でBGRA8へ変換 | 合成フレーム、再生、delay、Orientation。静止PNGの行単位事前縮小は適用しない |
| AVIF / BMP / TIFF等 | `image` のデコード経路からBGRA8へ正規化 | 対応形式・画質・失敗条件 |
| 動画サムネイル / Preview | `ff-sys` RAIIで demux / decode し、採用フレームだけを GPU→CPU 転送後、`libswscale` でBGRA変換・縮小する共通動画フレーム取得モジュール | 5%代表フレーム、Preview時刻・Scrub・Worker制御。Seek/Decodeのフレーム数・packet数・経過時間上限とgeneration/session中断を適用 |

WebPアニメーションは `BgraAnimationDecoder::new()` / `next_frame()` でBGRA8フレームを取得し、`BgraAnimationFrame` の `bgra`、`canvas`、`duration` を保持する。合成キャンバス、フレーム間隔、ループ、resetの意味を維持する。

静止WebPのBGRA出力は `libwebp-sys` の `WebPDecodeBGRAInto` を使用する。画像サイズ、stride、出力領域、FFI戻り値を検証する。

GIFの合成済みRGBA画素は最終BGRA8 bufferの生成時にチャネル順を変換する。

---

## OrientationとResize

Orientationは**画素位置の並び替え**であり、B/G/R/Aのチャネル順の変更ではない。`normalize_bgra()` は寸法とBGRA8の長さを検証し、alphaを含む4バイト画素を一体で移動する。Orientationごとの方式は次のとおり。

| EXIF | Orientation | 正規化 |
|---:|---|---|
| 1 | Normal | 入力bufferの所有権をそのまま移動 |
| 2 | FlipHorizontal | 行内の4バイト画素をインプレース反転 |
| 3 | Rotate180 | 4バイト画素列をインプレース反転 |
| 4 | FlipVertical | 対向行をインプレース交換 |
| 5 | Transpose | 単スレッド32×32タイルのout-of-place gather |
| 6 | Rotate90 | 同上 |
| 7 | Transverse | 同上 |
| 8 | Rotate270 | 同上 |

寸法不変のOrientation 2〜4は`Bgra8Pixels::as_mut_slice()`で変更する。内部bufferが単独所有なら追加画素bufferを確保せず、共有中ならcopy-on-writeで新しいbufferを得て共有元を保つ。寸法が入れ替わるOrientation 5〜8は出力画素bufferを一つ確保してタイル単位でコピーする。論理寸法、BGRAチャネル順、straight alpha、checked arithmetic、異常長のエラー、ゼロ寸法の扱いを維持する。向きの正規化を理由としてRGBAに戻さない。

Orientation画素方式以外は現行入力別のdecode・JPEG DCT縮小・Orientation・Resize順序、Resize filter、生成targetのままとする。

`fast_image_resize::PixelType::U8x4` は4チャネルデータとしてresizeを行う。入力も出力もBGRA8とし、resize前後のR/B交換を行わない。サイズ算出、texture上限、alphaの扱いを維持する。

Viewerの静止画はSpeed、Balanced、Quality、Originalを選択できる。SpeedはBilinear、BalancedとQualityはLanczos3で最終縮小し、Originalは必要時のみLanczos3で縮小する。JPEGのSpeed／Balancedは元画像の長辺と生成target長辺を比較し、ガードなしでtargetを下回らない1/8、1/4、1/2、1の最小縮小率でデコードする。Quality／Originalは原寸デコードする。CMYK/YCCKはWIC、ロスレスJPEGは原寸デコードを維持する。幅targetのサムネイル等は従来の論理幅とガードによる縮小判定を使用する。

JPEG以外の静止画はSpeed／Balancedで安全な場合に2×2平均の事前縮小を最大1回行い、Quality／Originalは事前縮小しない。Speedの通常JPEGと静止PNGは、論理元画像の長辺がFull Equivalent基準幅以上の場合、生成長辺を要求targetとFull EquivalentのHalf相当（切り上げ）の小さい方に制限する。それ以外は要求targetを維持する。Full／Halfの要求と生成寸法は別に扱い、基準幅はデコード条件と適合性判定に渡す。元画像は拡大しない。Originalは128MiBとGPU安全上限に収める。最終寸法に到達済みならリサイズしない。

JPEG XLは全画質モードで原寸BGRA8へデコードしてから既存の静止ラスターresize policyを使う。Speedは既存の大画像条件でtargetをHalf相当に制限し、Speed／Balancedで最終寸法を下回らない場合のみ2×2平均の事前縮小を最大1回行う。Speedの最終filterはBilinear、Balanced／Quality／OriginalはLanczos3。Qualityは事前縮小せずFull相当targetへ直接縮小する。OriginalはGPU寸法上限または128 MiBの最終BGRA上限にかかる場合だけ縮小する。サムネイルは従来のサムネイル幅設定を使い、Viewerの画質設定から独立する。`high_precision`は全モードでOFFとする。

JPEG XL decoderの出力は、JPEG XL内の色表現に従ったprofile値であり、GPUIの表示経路はICC profileを保持・変換しない。XYB入力はdecoderの出力profile方針に従いsRGBへ出力される場合がある一方、非XYBのICC入力ではprofileに関連付いた数値がBGRA8として渡る。したがって非sRGB ICC画像の表示色が正しく管理される保証はなく、この変更はICCからsRGBへの一律変換を追加しない。既存GPUI経路の色管理範囲を超えるICC伝播・表示変換は別課題とする。

静止PNGのViewer経路はSpeed／Balancedで `decode_png_half_rows()` を試し、それ以外の画質ではこの専用経路へ入らない。専用経路は、既存の2×2平均1/2事前縮小が成立し、入力が8bit・非インターレース・偶数寸法・Orientation Normalの場合に限り適用する。IHDRのGrayscale、RGB、Indexed、GrayscaleAlpha、RGBA（color type 0/2/3/4/6）を `png::Transformations::EXPAND` で展開し、展開後の出力が8bit Grayscale／GrayscaleAlpha／RGB／RGBAのいずれかである場合に処理する。IndexedとtRNSは展開後の実際の出力形式に従い、未対応の出力レイアウトは通常経路へ戻す。

2行ずつ読み、再利用する1行bufferとhalf-size出力bufferだけを使ってBGRA変換と2×2平均を一体化する。元の論理幅・高さと既存のOrientation契約を維持するため、通常経路が行う画像全体のRGBA8化、原寸BGRA変換、事前縮小を重ねて実行しない。平均は各出力チャネルへ個別に適用し、丸めは `(sum + 2) / 4`、alphaはstraight/unpremultipliedのまま平均する。RGBのalphaは255。Speedの `full_equivalent_w` によるtarget制限、既存の1/2縮小適用条件、出力寸法、最終Speed Bilinear／Balanced Lanczos3は変更しない。

容量と失敗処理も専用経路の適用条件である。`image::Limits::default().max_alloc` をPNG decoderの `png::Limits::bytes` に設定し、decoder出力長、行長、half-size BGRA出力長、行＋出力buffer合計をchecked arithmeticと同じ上限で検査する。上限超過やレイアウト非対応は既存 `image::load_from_memory()` 経路へ戻し、その経路のdecoder制限・エラーを維持する。乗算・加算overflow、`try_reserve_exact()` によるbuffer確保失敗、行長不一致、行デコード失敗、`reader.finish()` の終端検証失敗はエラーとして返す。高速経路でPNGを読み終えた場合は `finish()` の検証後に結果を返す。

奇数寸法、16bit、Adam7、非Normal Orientation、APNG、既存の事前縮小条件を満たさない入力、未対応の展開後レイアウトは従来経路を使用する。Quality／Originalは原寸RGBA8化・BGRA変換後、既存仕様のまま事前縮小せず最終リサイズへ進む。APNGは静止画の行単位処理・1/2事前縮小に入れず、既存の合成フレーム・delay処理を使用する。

画素比較・透明度処理・暗色化などの色演算はBGRA8のチャネル順を明示して行う。Library history thumbnailの暗色化はB/G/Rを同一係数で処理する。

---

## サムネイルWebPエンコードとディスクキャッシュ

RAM上の `DecodedImage` はBGRA8、ディスク上のサムネイルは**WebP圧縮バイト列**とする。

`encode_webp()` は `libwebp_sys::WebPEncodeBGRA`、lossy quality 80を使用する。BGRA bufferをRGBA専用APIへ渡さず、出力領域は `WebPFree` で解放する。ディスクcacheはsource revisionに従って有効性を判定する。エンコードのためのBGRA→RGBA変換は行わない。

デコード・エンコードともWebP標準の圧縮バイト列を扱う。ディスクキャッシュの互換性は圧縮形式と保存条件によって決まり、RAM上の画素順に依存しない。

Thumbnailの500px保存幅、表示幅、Previewのruntime-only性質、ソースrevision、failure-cache、保存／削除、Page Mapとの責務分離を維持する。Page Mapのメタデータ生成は画素順の変更対象ではない。

---

## 非圧縮キャッシュと所有権

`DecodedImage` / `FrameData`、Worker結果、L2のReady、interactive cache、SPAD Ready、L1 GPU warmupへの供給元は、すべてBGRA8の同一契約にする。

- L2：`Policy → Planner → Manager → BgraPageCache` の順序、protected pages、admission / eviction、Too-Large判定、byte budgetを維持する。
- SPAD：Next / Prev worker、target別budget、ready / failed、stale drop、本移動後だけのpromotionを維持する。本移動前のTexture化やL2へのseedは追加しない。
- L1：Future / History、`RenderSignature`、表示要件、GPU textureサイズ、warmupと再利用の判定を維持する。L2が退避されても既存Textureの寿命は従来どおり独立する。
- Library：サムネイル、動画poster、PreviewはBGRA8でUIへ渡す。可視画像を保護し、256MiBのキャッシュ予算に従って保持する。
- バイト計算：BGRA8は1画素4バイトとし、容量、MiB切上げ、admissionの優先順位は各キャッシュの設計に従う。

L2の内部型は `BgraPageCache`、`BgraReadyEntrySnapshot`、`TooLargeForBgBgra` とする。ユーザー設定の保存キーは互換性のため `viewer_rgba_cache_max_mb` とする。

### コピーと所有権の不変条件

- Orientation 1は検証後の入力所有権を移動する。Orientation 2〜4は`Bgra8Pixels::as_mut_slice()`のcopy-on-write契約を使い、単独所有bufferを再利用し、共有中のbufferを変更しない。Orientation 5〜8は単スレッド32×32タイルのout-of-place処理を使う。
- L1登録時は `Arc<Vec<FrameData>>` が単独所有ならフレームbufferをmoveする。共有中はL2 / SPAD側の所有権を保ち、GPUIの `image::Frame` が必要とするCPU bufferのcopyだけを行う。
- Library結果の採用では単独所有への移行を試し、共有中の場合に限って表示用の所有bufferへcopyする。
- 動画サムネイルはWebP encode後に画素bufferをReadyへmoveし、encodeのために `DecodedImage` 全量をcloneしない。動画サムネイルとPreviewは `VideoFrameSource` で採用フレームを `libswscale` によりBGRA8へ変換・縮小する。FFmpegの出力planeからstrideに従って各行の有効画素を連続bufferへcopyし、`Bgra8Pixels` に所有権を渡す。後段の `fast_image_resize` は使用しない。
- 共有中のbufferを破壊的に変更しない。frame更新、stale result排除、GPU Texture寿命、メモリ予算、優先順位、再試行を維持する。

### Viewer静止画RenderImage生成のスレッド境界

Viewer静止画の`render_image_shared_cancellable()`は、L2 hit、新規decode結果、Future、SPAD本移動後の共通生成Workerから呼ぶ。Worker入力はBGRA8 `Arc<Vec<FrameData>>`、`max_texture_side`、取消フラグであり、GPUI `RenderImage`生成はCPUのみで行う。gpui-pre 0.3.15の`RenderImage::new()`はatomic ID採番と所有Frameの保持だけを行い、Window/Appには依存しない。WorkerからUI Entity、L1/L2/SPAD状態、GPU APIを変更しない。

入力Arcと各`Bgra8Pixels`が唯一所有なら既存規則どおり画素Vecを`image::Frame`へmoveする。共有時はBGRA8を出力bufferへ一度copyし、最大8 MiB chunkの境界でVisible優先cancelを確認する。チャネル順、delay、寸法検証、予約計算は従来どおり。Visible完了時は出力Arcを`PendingVisibleDisplay`へ渡し、該当request予約を解除する。holdは最大2静止page、各`4 × S²` / 合計`8 × S²` bytes以下で同一画像IDを一度数える。両側確定後のsnapshotがArcを所有し、キャッシュ登録・退避と独立して保持する。refreshでは適合する同じArcを使用する。失敗・取消時はrequestと不要なholdを終結させる。Animationの`render_image_borrowed()`は従来のUI側経路を維持する。

Decode要求と静止画生成結果が同じ実行中表示位置を参照する。入力による最新目標更新で実行中の画素・生成予約を無効化しない。左右の片側hitはその実行中需要に保持し、両側L2 ReadyならDecodeせず生成へ進む。現行の1 Visible実行枠と予約上限を使う。

候補・開始・完了未採用・L1採用を別段階とする。Futureは新計画で選択中のReady画素から開始し、CPU枠・RAM・待機中Visibleを既存Coordinatorで調停する。表示未確定中にFutureの単一大画像排他予約は開始しない。通常Decode待ちだけでは適格な通常Futureを一律停止しない。枠解放・結果・需要やReady更新で再評価する。予約と枠の条件は [SimpleStreaming.md](SimpleStreaming.md) に従う。

Visible resolveはL2の適合signatureと入力Arc/revisionを一度の読取で解決し、Busy・miss・Readyを区別する。生成中の側のDecode結果は既存groupで代替として待機させる。表示用の保持上限と実行枠は従来どおり。


Workerの`Result<Arc<RenderImage>, RenderImageBuildError>`は、要求IDを保持するUI側の処理が弱いViewer Entityへ返し、request ID・session/open/document generation・page/signature・content revision・`DisplayRequirement`・texture上限をUIで再検証してL1へ採用する。失敗による再試行抑止は、要求時のnavigationとsource条件に結び付ける。生成失敗・cancel・staleのbufferはL1登録前に解放する。現在Visibleの生成failure/reject/retry suppressionは有効な代替sourceを再解決し、SPADなら通常decode fallbackを優先する。代替がなければfailure reason付きterminal errorを現在需要へ渡し、Future-only、stale、cancelled errorは表示errorにしない。`paint_image`、`drop_image`、pin、GPU atlas upload、retire/retryはUI threadのままにする。

---

## 設計原則

```text
圧縮入力の形式は変えない
デコード境界でBGRA8を確定する
内部の非圧縮画素をRGBA/BGRA混在にしない
Orientation / Resizeで色順を変えない
ディスクWebPへBGRAをRGBAとして渡さない
L2 / SPAD / L1の容量・寿命・優先順位を変えない
色順変換と所有権・コピーの責務を分離する
```
