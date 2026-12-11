# sample/astrogre (ASTrust) — Ruby (Onigmo) 互換の正規表現エンジン

astrogre は Ruby / Onigmo 互換を目指す正規表現エンジンで、ASTrust（Rust）版。
ASTro（C）版は `~/ruby/astro/sample/astrogre/` にある。saruby の `Regexp` / `String#match` などはこのエンジンで動く。

## 全部 Rust なのか、saruby とは Rust でつながっているのか

- はい。エンジン本体は全部 Rust で、`src/` は約 2.1 万行（うち `uniprops.rs` が約 1.2 万行の生成物、手で書いた分は約 9 千行）。`.c` / `.h` は無い（`find` で確認）。
- saruby とも Rust でつながっている。FFI や C ABI の橋は無く、`sample/saruby/Cargo.toml` の path 依存（`astrogre = { path = "../astrogre" }`）で rlib として静的にリンクする。`sample/saruby/src/regex_engine.rs` が `Enc` / `Regex` / `OPT_*` などを再輸出するだけ。
- 例外（確認済み）: AOT の生成コードを読み込むために `runtime/astrust.rs` が libc の `dlopen` を `extern "C"` で宣言している。これは正規表現の橋ではなく、焼いた `all.so` を読む仕組み。

## 構成

| 場所 | 内容 |
|---|---|
| `node.def` | マッチノード（約 30 種）の定義。継続渡し（CPS）で、探索ループ自体もノード |
| `astrogre_gen.rb` | `node.def` から `src/node_{head,eval,dispatch,hash,specialize,dump,replace,free}.rs` を生成（`../../lib/astrustgen.rb` を使う） |
| `src/re.rs` | 正規表現パーサ（パターン → AST） |
| `src/cps.rs` | AST → CPS ノード列への lowering、`Regex` 型 |
| `src/uniprops.rs` | Unicode プロパティ表（生成物、手で直さない） |
| `src/lib.rs` | rlib の入口。`runtime/astrust.rs`（ASTrust 共通ランタイム）を `#[path]` で取り込む |
| `src/main.rs` | `are` コマンド |
| `tools/gen_uniprops.rb` | CRuby の `enc/unicode/<ver>/name2ctype.h` から `uniprops.rs` を作る（現在 Unicode 17.0.0） |
| `test/` | CRuby と突き合わせる差分テスト |
| `bench/aot_bench.sh` | `are` の interp と AOT の探索時間比較 |

生成の流れ: `node.def` → `astrogre_gen.rb` → `src/node_*.rs` → cargo → `libastrogre.rlib` と `are`。
`uniprops.rs` は別で `ruby tools/gen_uniprops.rb <name2ctype.h> > src/uniprops.rs`。

AOT: `are --aot-compile` は探索を実行したあと、パターンのノードを特化した Rust を rustc で `code_store/all.so`（cdylib）にし、
次回以降（`--plain` なし）はそれを `dlopen` してノードのディスパッチャを差し替える。特化コードは `are` と同じ `libastrogre.rlib` に対してコンパイルされる
（`src/main.rs` の `bake_config`。ビルド ID が合わなければ読まない）。saruby 側の AOT も同じ rlib を使う（saruby 側の詳細は未確認）。

## ビルドとテスト

`Makefile`（このディレクトリ）の target:

```sh
make          # = make are。node_*.rs を生成して cargo build --release、are と libastrogre.rlib をここへコピー
make test     # are を作ってから test/run.sh
make clean
```

- `test/run.sh`: `test/` の別 crate（`regex_test`）をビルドし、`gen.rb` が作る `cases.tsv`、`anystar.rb` の先頭 `.*` の表、1MB の stress を CRuby の結果と比べる。
  `./run.sh fuzz N SEED` でランダムな差分テスト、`./run.sh bench` で 1MB の走査速度。
- saruby 側のビルド（`make -C sample/saruby`）は `../astrogre/src/*.rs` と `../astrogre/node.def` が依存に入っていて、変更すると再ビルドされる。
- この README を書いた時点では、ビルドとテストは実行していない（コマンドは Makefile / run.sh の記述から）。

## `are`

```sh
are [-c] [-o] [-n] [-i] [--plain|--aot-compile] PATTERN FILE
```

`-c` 件数、`-o` マッチ部分のみ、`-n` 行番号、`-i` 大小無視。ファイルは 1 つだけで、行ごとではなくバッファ全体をスキャナノードが走る。
`ASTROGRE_VERBOSE=1` で探索時間などを stderr に出す。

## C 版との差

todo の「astrogre の `are` を ASTro（C）版の grep 相当に揃える」（P3、後回し）が一覧。C 版にあって Rust 版に無いもの:

- オプション: `-v -w -F -l -L -H -h -A/-B/-C --color`
- `.gitignore` を見る再帰、複数ファイル、並列
- `--engine=onigmo`、prefilter（memmem / memchr / byteset / range / Truffle / Aho-Corasick）、`--aot` での探索ループごとの特化、bench-rg

エンジン（パターンの対応範囲）の差は未調査。saruby 経由では CRuby との差分テストと rubyspec で見ている。

## メモリ管理

- コンパイル済み `Regex`（ノードと表は Rust heap の生ポインタ）は、saruby の `RRegexp`（`src/regexp.rs`、`re: Option<Regex>`）が持つ。
- `impl Drop for Regex`（`src/cps.rs`）が全ノードを `free_node` で解放する。Regexp オブジェクトが GC で回収されると `RRegexp` が drop され、Regex も解放される。
- `Regex` は `Send` / `Sync`（ノードはマッチ中不変、マッチごとに別の `Ctx`）。
- 未確認: コンパイル済み Regex の大きさを GC に外部メモリとして申告しているか（todo に別項目あり）。
