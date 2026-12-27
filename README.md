# Mycarrier

Linux の Postfix と Dovecot を日本語の Web 画面から管理する Rust サービスです。PostgreSQL が設定の原本です。Web と Unix ソケットの HTTP API は同じ処理を呼び出します。

- ログイン用メールアドレスと受信ルールを分離し、パスワードはランダムソルト付き Argon2id で保存します。
- ドメイン名だけで追加できます。MX ホスト名と IP は共通です。DNS 10 項目の期待値と照会結果を比較できます。
- [Thunderbird Autoconfig](docs/install.md#thunderbird-autoconfig) で登録ドメインの受信・送信設定を配信できます。CNAME の検査と HTTPS 証明書の自動取得に対応します。
- ドメインごとに DKIM 鍵ペアを作成できます。DNS 用 TXT は引用符付きの200文字区切り、行ごと、または1行でコピーできます。
- Web 画面から Let’s Encrypt の認証テストと証明書の取得を実行し、Postfix と Dovecot に反映できます。HTTP-01 では自動更新し、DNS-01 では手動で TXT を登録します。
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

結合テストは一般ユーザーで実行します。一時ディレクトリに独立した PostgreSQL クラスターを作り、TCP 待受を無効化し、終了時に消去します。HTTP 認証、公開 XML と管理 API の分離、ドメイン変更の反映、Unix ソケット、同時書き込み、ルール、アカウントの作り直し、メール閲覧、復元、移動中のクラッシュ相当の状態、停止中の期限切れを検証します。テスト専用の `--standalone` はサービス制御を実行しません。

配備済みの専用 Ubuntu テスト環境で `sudo tests/listeners.sh` を実行すると、隔離したネットワークで Postfix と Dovecot を起動し、587・993 の待ち受けアドレスの追加と取り消し、25・143 の公開範囲を検証します。

ACME の結合テストは、配備済みの専用 Ubuntu 26.04 テスト環境で `sudo apt install pebble` の後、`sudo tests/acme.sh` を実行します。Linux のネットワーク・マウント・PID 名前空間に隔離し、実際の Certbot と Pebble を使います。実サービスの再読み込みと postfix check は代替コマンドで模擬し、テスト発行、本番相当の発行、反映失敗時の復旧、HTTP-01 の standalone から webroot への移行と強制更新、TXT 照合を確認します。公開 CA への発行申請は行いません。

## 配布

ローカルで配布物を作る場合は Git の作業ツリーで `./scripts/package.sh` を実行します。ビルド環境のパスを置換し、配布対象の Git 管理ファイルとバイナリーだけを、所有者名を含めずに `target/dist/` にまとめます。配布物の動作確認には次を使います。

```sh
(cd target/dist && sha256sum -c SHA256SUMS)
mkdir -p target/check
tar xzf target/dist/mycarrier-linux-x86_64.tar.gz -C target/check
MC_TEST_BINARY="$PWD/target/check/target/release/mycarrier" tests/integration.sh
```

結合テストは毎回ホスト名とテスト用 IP を生成し、アカウント・ドメイン・ルール・ゴミ箱・DKIM 鍵のない状態から開始します。稼働環境の PostgreSQL、メール、管理トークン、証明書を配布物に含める必要はありません。新規導入時のホスト名と IP、待ち受け範囲、DNS 登録、証明書の取得については[初期設定手順](docs/install.md)を参照してください。

[GitHub リポジトリ](https://github.com/JUN-SUZU/Mycarrier) からソースを取得します。GitHub Actions は push と pull request でテストし、Linux x86_64 用の配布アーカイブと SHA256SUMS を作成します。メンテナーが `v` で始まるタグを push すると、テスト成功後に同じ成果物を GitHub Releases に公開します。

ライセンスは [GPL v2](LICENSE) です。
