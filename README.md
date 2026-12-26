# Mycarrier

Linux の Postfix と Dovecot を日本語の Web 画面から管理する Rust サービスです。PostgreSQL が設定の原本です。Web と Unix ソケットの HTTP API は同じ処理を呼び出します。

- ログイン用メールアドレスと受信ルールを分離し、パスワードはランダムソルト付き Argon2id で保存します。
- ドメイン名だけで追加できます。MX ホスト名と IP は共通です。DNS 9 項目の期待値と照会結果を比較できます。
- ドメインごとに DKIM 鍵ペアを作成できます。DNS 用 TXT は引用符付きの200文字区切り、行ごと、または1行でコピーできます。
- 完全一致と正規表現は同じ優先順位表に並びます。先頭から最初の一致を選び、指定された全メールボックスに配送します。ドラッグ、上下ボタン、配送テストに対応します。
- 削除したメールは独立したゴミ箱で168時間保管し、原文プレビューと新規アカウントへの復元ができます。

[インストールと初期設定](docs/install.md) · [外部 API 仕様](docs/api.md) · [設計と運用](docs/operations.md)

## 開発環境での確認

Rust 1.93、PostgreSQL 18、Postfix 3.10、Dovecot 2.4.2 を使い Ubuntu Server 26.04 で検証しました。配備スクリプトはこの構成の専用ホスト向けです。Dovecot 2.3 の構文には対応していません。

```sh
sudo apt install cargo rustfmt rust-clippy build-essential postgresql postgresql-client libpq-dev python3 openssl
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
tests/integration.sh
```

結合テストは一般ユーザーで実行します。一時ディレクトリに独立した PostgreSQL クラスターを作り、TCP 待受を無効化し、終了時に消去します。HTTP 認証、Unix ソケット、同時書き込み、ルール、アカウントの作り直し、メール閲覧、復元、移動中のクラッシュ相当の状態、停止中の期限切れを検証します。テスト専用の `--standalone` はサービス制御を実行しません。

## 配布

[GitHub リポジトリ](https://github.com/JUN-SUZU/Mycarrier) からソースを取得します。GitHub Actions は push と pull request でテストし、Linux x86_64 用の配布アーカイブと SHA256SUMS を作成します。メンテナーが `v` で始まるタグを push すると、テスト成功後に同じ成果物を GitHub Releases に公開します。

ライセンスは [GPL v2](LICENSE) です。
