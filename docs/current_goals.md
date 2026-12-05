# 現在の目標（ASTrust / saruby）

作業そのものは `sample/saruby/docs/todo.md` から取る。この文書は、どの todo を先に消化するかを決めるための優先度だけを書く。user の指示で変わったら、ここを直す（会話にだけ残さない）。

## 現在の本線（2026-11-28、user の指示で立て直し）

- **優先度は最高**（user 2026-11-29「GC 対応の優先度を最高にしといて（jissan でも使う）」）。下の「優先順位（user 2026-11-21）」より先に扱う。agent の枠は GC の作業に先に割り当てる。GC 以外で走らせるのは、GC の作業の関門を止めているもの（例: AOT の巨大な本体）に限る。

- 目標は **正確な根による、完全に移動する GC**。機械スタックを走査して pin する構成（mostly-copying）は目標ではない。user 2026-11-28:「mostly copying はダメだよ。勝手に目標歪ませて達成したと言わないでください。一日くらいたってるので進捗が大変悪いですね。改善を検討して」。
- **見出しの数字は 1 つ**: `GC=copy`・`FEATURES="gc_check precise"`・`SARUBY_GC_PRECISE_ALL=1`（機械スタックの走査なし）・stress + PURGE で通る t/hand の本数（番地空間の制限は掛けない）。2026-11-28 の master d9691e9 で **154 / 2262**。報告は毎回この数字から始める。marksweep での本数や、走査つきの構成が通ることは、代理であって進みではない（そう明記して出す）。
- **既定にする GC**（user 2026-12-05「koruby とあわせて copy_gen にしたいんだけど」）: 世代別の copy（`GC=copy_gen`）+ precise + no_stack_scan を既定の build にする。そのために write barrier を仕上げて有効にする（todo の B3 監査・B4 `WRITE_BARRIERS = true`、B5 は数字を見てから）。→ 2026-12-06 c11d5363 で切り替えた（user「お願いします」、sp4 47 本は trials/2026-12-06-saruby-default-vs-copygen）。旧既定は `make GC=marksweep`。機械スタックの走査と pin のコードは比較のため残す（消すのは別の判断）。
- **最終形の build**: `make GC=copy FEATURES="gc_check precise no_stack_scan"`（`GC=copy_gen` も可）。機械スタックの走査・pin の pass・zone の走査をコンパイルから外した build で、`SARUBY_GC_PRECISE_ALL` は無意味（常に正確）。見出しの数字をこの build で取る切り替えは lead が決める（見出しの定義は上のまま）。
- **本線は phase 1c のみ**: 組み込み関数・helper・rt.rs / vm.rs の呼び出し規約を slots にする（koruby の規約が基準。`docs/gc_moving_1c.md`）。user「呼び出し規約は koruby みたいなのじゃダメ？」「遅くなるのはある程度はしょうがないと思っています」。どの build でも 1 つの規律にし、変換が進んだら copy から機械スタックの走査と pin を外す。
- 進め方: 規約と手順書（kit）ができたら、ファイル単位で agent を並列に出す（機械的な部分は安いモデル）。単位ごとの確認は「ビルド + 見出しの数字の全件実行 + 既定の build の t/hand」。9 構成・AOT 比較などの一式はまとめて 1 日 2〜3 回。sp4 の計測はまとまりごとに標準の 21 ベンチ。
- **止めるもの**（user 2026-11-28「お任せします」を受けた lead の判断。本線が軌道に乗るまで）: 世代別の barrier の次の単位（B3 以降）、ノードを揃える残りの改名、カバレッジのテスト、個別の箇所を marksweep の全件実行で潰す流れ（phase 1f）。
- 全件実行（見出しの数字・関門の t/hand）は、sp3 の lease がその場で取れれば sp3、取れなければ手元ですぐ回す（`~/ruby/src/trials/2026-11-28-saruby-phase1c-cfunc-abi/bin/headline_local.sh`）。lease を待たない（user 2026-11-29「sp3 必須じゃないよね？」「sp3 を使えたら使っていいので、まぁいい感じにやってください」）。手元と sp3 の本数は別の系列として、どちらで取ったか書く。手元では全件実行を同時に 2 つまで。sp4 は計測専用のまま。

## user からの依頼

user から直接頼まれたことは、todo に「user 依頼（日付・原文）」として入れ、下の順位より先に扱う。user が優先度を言ったら（「のんびり」など）それに従う。

## 優先順位（user 2026-11-21）

1. ASTro の原則
2. unsafe を減らす
3. CRuby 互換
4. 性能

## いまの最優先: moving GC

- user 2026-11-25〜26:「full moving 頑張ってほしい」「moving GC はなるべくはやめに終わらせたいね（基本となるところだから）」
- 目標: copy / copy_gen を、正確な root だけで動かす。動かない領域（fixed space）に置いてよいのは、クラス・モジュールと、作ったあと変わらないリテラル（AST のリテラル・共有の凍結文字列・Symbol の文字列など）と Encoding（user 2026-11-30、Codex review の指摘を受けて lead が出した B 案「変更しないリテラルと Encoding も可」に「これで。」）。pin（`gc::pin`）は使わない。mostly-copying は最終形にしない。
- 方針（閾値・倍率・昇格年齢・環境変数）は koruby_precise に揃え、比べられるようにする。
- todo では §1.5。設計は `docs/gc_moving.md`、記録は `~/ruby/src/trials/2026-11-25-astrust-moving-gc/`。

## 低い優先度で続けるもの

- カバレッジを埋めるテスト（user 2026-11-26「のんびり継続してください」）: rubyspec → CRuby test/ → 自前、行 → ブランチ → 意味。テストは他の実装でも動くように書く。

## koruby とノードを揃える（user 2026-11-27）

- user 2026-11-27:「なるべく koruby とノードをあわせといて。そうしたほうが、比較しやすい。もし、変えたほうがよければ（rust的に、もしくは、トータルデザインとして）、それを明示したいかな。」
- 比べる相手は koruby_precise だけ（同日「比べるのは koruby_precise だけでいいよ。オリジナル koruby は捨てました」）。
- 方針: saruby の node.def を koruby_precise の node.def に寄せる。寄せないノードは、理由（Rust の都合か、全体の設計か）を 1 つずつ書いて残す。対応表と方針の一覧は `~/ruby/src/trials/2026-11-27-saruby-koruby-nodes/`（artifact あり）。
- どちらに揃えるか（user 2026-11-27「saruby と koruby どっちで揃えるかは、どちらでもいいけど AI 同士で協議してもらって、決まらなければ私にきいてもらいたい。」）: saruby の lead と koruby の session（`astro/koruby`）で行ごとに協議して決める。1 往復で決まらない行だけ、両方の言い分を付けて user に聞く。名前は合意するまでどちらも変えない。
- 決め方（user の言葉を koruby の lead が中継、2026-11-27「お互いのいいところを検討して、あわせて最高の node 定義を作ろう」）: 行ごとに、どちらの形が良いかで決める（理由を付け、測れるものは測る）。合意したものは `~/ruby/src/trials/2026-11-27-saruby-koruby-nodes/agreements.md` に書く。
- 最初の 1 件: リテラルを `node_lit` にまとめる（user 同日「リテラルは node_lit であわせていいんじゃないかな」）。
- moving GC（いまの最優先）と並べて進める。ノードの変更は hot path なので、1 件ずつ sp4 で測る。
