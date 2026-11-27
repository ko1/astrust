# 現在の目標（ASTrust / saruby）

作業そのものは `sample/saruby/docs/todo.md` から取る。この文書は、どの todo を先に消化するかを決めるための優先度だけを書く。user の指示で変わったら、ここを直す（会話にだけ残さない）。

## user からの依頼

user から直接頼まれたことは、todo に「user 依頼（日付・原文）」として入れ、下の順位より先に扱う。user が優先度を言ったら（「のんびり」など）それに従う。

## 優先順位（user 2026-11-21）

1. ASTro の原則
2. unsafe を減らす
3. CRuby 互換
4. 性能

## いまの最優先: moving GC

- user 2026-11-25〜26:「full moving 頑張ってほしい」「moving GC はなるべくはやめに終わらせたいね（基本となるところだから）」
- 目標: copy / copy_gen を、正確な root だけで動かす。クラスなどを動かない領域に置くのは可。mostly-copying は最終形にしない。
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
