# ASTrust / saruby

進め方は ~/ruby/src/agent-process/PROCESS.md に従う（lead・subagent とも §10 は必ず守る）。以下はこのプロジェクトの profile。

## プロジェクト profile

- 目標と優先度: `docs/current_goals.md`（作業は todo から、この優先度で選ぶ）
- 常時の agent 数: 下限 2 本（下回ったら起動する）。上限は資源と、触るサブシステムが重ならないかで決める（根拠のない上限は付けない）
- 照合先（oracle）: CRuby master `~/ruby/install/master/bin/ruby`（koruby と同じ。nightly `~/.local/bin/ruby-master-nightly` が毎朝ビルドし、sp3 / sp4 にも配る）。二番目の確認は 4.0.10
- ビルド構成: `make`（default = `GC=copy_gen` + `ROOTS="precise no_stack_scan"`、user 2026-12-05 に koruby と揃えて切り替え）/ `make FEATURES=gc_check` / `make GC=marksweep`（旧既定、比較用）/ `make GC=bitmap` / `make FEATURES=raw_stack`（sample/saruby で）。release は codegen-units = 1
- 関門（コマンド）:
  - GC・rooting を触るもの: CodeQL の ratchet `sh sample/saruby/codeql/gate.sh` を変更の前後で（exit 0。user 2026-11-29「CodeQL なり検査器が使えるようなら…活用してみてください（とくに sonnet とかで）」）
  - 警告: 各ビルドのログで `grep -c '^warning'` が 0
  - t/hand: rubyharness の `t/hand`（`~/ruby/rubyharness`、Makefile の `-include $(RUBYHARNESS)/harness.mk`）を master と比べる
  - AOT と `--plain` の比較、`reuse_test` / `aot_fork_test`
  - t/cov: `bash ~/ruby/rubyharness/t/cov/run_suite.sh "$PWD/saruby"`（絶対パスで渡す）
  - rubyspec（大きな変更のとき）
  - GC: `make FEATURES=gc_check` + `SARUBY_GC_STRESS=1`（stress が効いていることを GC.count で確かめてから）。`SARUBY_GC_PRECISE_ALL=1` はマシンスタックを走査しない
- 関門の頻度（user 2026-12-01「テストを全部まわすのは数時間に一度でいいんじゃないの」）: merge ごとは軽い関門（触ったファイルだけ。既定と終わりの形のビルド、警告 0、heap_audit、`make -C sample/saruby gen-check`（生成物を手で直していないか、2026-12-10）、関係する t/hand を merge 前と比較、終わりの形 + stress）。全部の関門（6 構成・t/hand 全件・reuse / aot_fork・t/cov）と見出しの計測は約 3 時間に 1 回、その間の merge をまとめて確かめる。落ちたら `git bisect` で merge を特定する
  - agent の関門も関連する箇所だけ（user 2026-12-01「関連する箇所だけでいいんじゃないかな」）: 変更前のビルドは作らない（比べる相手は master の出力か最新の見出しの crash / timeout 一覧）。関係する t/hand は 100 本まで、stress は終わりの形のビルドだけ。reuse / aot_fork は AOT の経路を触ったときだけ。CodeQL の ratchet と命令数の計測は agent ではやらず、lead の 3 時間ごとの全部の関門に回す（user 2026-12-01「CodeQL と命令数の計測も要らないんじゃない？」）。例外: 呼び出し・ブロック・例外の入口など全部の実行が通る経路を変える agent だけは命令数を測る
- 安全性の指標: `ruby tools/heap_audit.rb | tail -n 1` の総数（2026-11-26 時点 396）。増やすときは SAFETY コメントと一覧
- 計測機と排他: sp4（計測対象、専用）/ sp3（比較・負荷生成）。必ず `~/.local/bin/bench-lease claim / check / release`（sandbox の外で）。継続して追う数字は sp4
- 重いジョブのラッパー: `~/.local/bin/saruby-heavy`（空きメモリ ≥10GB で入場、本数の上限なし）。lease を待つコマンドは包まない
- todo: `sample/saruby/docs/todo.md`（テストで出た問題は §3.5）
- 済みの記録（done）: `sample/saruby/docs/done.md`（todo の整理で、済みの項目を元の節見出しの下に新しい順で移す。まだ無ければ作る）
- 実験と台帳: `~/ruby/src/trials/yyyy-mm-dd-saruby-…/`、`~/ruby/src/ideas/`（`ruby index.rb > README.md` で索引を作り直して commit）
- 上流の不具合の記録: `~/ruby/src/trials/2026-11-24-cruby-oddities/`（artifact あり）
- 未マージの記録: `~/ruby/src/unmerged/astrust/yyyy-mm-dd-<slug>/`（git 管理。`~/ruby/src/agent-process/bin/wt-archive` で作る）。tag は ASTrust repo の `unmerged/<slug>`
- worktree: すべて `.claude/worktrees/`（harness の既定）。harness は session の間 agent の worktree を lock するので、終わった agent の分は `wt-reap --apply --force-locked --keep <走っている agent>...` で消す
- 比べたい兄弟の実装: koruby_precise（`~/ruby/astro/sample/koruby_precise`。user 2026-12-05: ASTro 側で `sample/koruby` に改名する予定。改名後はそちらを見る。パスを書き込んだスクリプトは両方を探すか、改名後に直す）。呼び名は「saruby (ASTrust)」「koruby (ASTro)」。GC の方針（閾値・倍率・昇格年齢・環境変数）は koruby に揃える
- タイムゾーン: JST（マシンは UTC）
- このプロジェクト特有の注意:
  - agent はなるべく Sonnet（user 2026-11-29「なるべく sonnet で agent 動かすようにしといて」「sonnet でも解決できるならいいんだけど。変なコード返して来たら leader が頑張る」）。GC・hot path も Sonnet に出してよい。品質は lead の監査で担保する（差分を全部読む・関門を自分で回す）。おかしな結果は lead が直すか、その部分だけ強いモデルに回す
  - OS やプロセスのメモリとのやり取りは、safe な手段が無ければ unsafe 可（user 2026-11-25）
  - 性能の数字は codegen-units = 1（9d71e1d）以前と以後で別の系列
  - テストは他の実装（CRuby / koruby）でも動くように書く
  - この機械では sandbox が起動しないことがある（nested user namespace）。その場合は sandbox の外で走らせる
