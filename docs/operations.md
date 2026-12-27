# 設計と運用

## 設定と配送

単一 Linux ホスト上の1インスタンスを対象にします。アカウント、ドメイン、DNS の期待値、ルールと配送先、共通ホスト名と IP は PostgreSQL にあります。メールボックスは UUID を使う Maildir です。Postfix と Dovecot の接続設定にはアカウントやドメインの一覧を出力しません。変更のたびにマップを再生成する必要はありません。

1. Postfix が [socketmap](https://www.postfix.org/socketmap_table.5.html) で domains と aliases を照会します。Mycarrier はリビジョンを読み、変更時に単一 SQL 文で取得したスナップショットから判定用のキャッシュを構築します。Web のテストも同じ関数です。
2. 登録した受信ドメインだけを検索します。正規表現は Rust regex のサイズ制限を設け、完全一致と同じ順序で処理します。すべての配送先は実在するアカウントへの外部キーです。ルールを別ルールに転送できない構成で循環を防ぎます。
3. 最上位の一致だけを内部の `UUID@mailbox.invalid` 群に展開します。このドメインはユーザーが登録できず、直接の SMTP RCPT では受信者として認めません。該当なしは NOTFOUND、DB 障害は TEMP を返します。受信拒否、再試行、配送失敗通知は Postfix が担当します。
4. Postfix は LMTP で Dovecot に配送します。[Dovecot SQL](https://doc.dovecot.org/2.4.3/core/config/auth/databases/sql.html) は読み取り専用ビュー mail_users を参照します。passdb がログインアドレスと Argon2id ハッシュを照合し、userdb が内部 ID を保存先に変換します。ログイン名を変えても配送先と保存先は変わりません。既存の認証済み接続はパスワード変更だけでは切断しません。

## 一貫性と障害復旧

- メール領域に対する flock で多重起動を防ぎます。更新・ゴミ箱閲覧・期限切れ処理は1つの排他ロックを通ります。更新は If-Match と DB の version を照合します。HTTP 切断後も開始した書き込みを完了させます。PostgreSQL を直接編集したり、別ホストから同じ DB を更新したりしないでください。
- 重複を一意制約で防ぎ、参照中のアカウントとドメインの削除は拒否します。参照中のドメイン名の変更も拒否します。ルールの削除では配送先との関連行も物理削除します。
- メールの作成・削除・復元では movement に操作種別と UUID を先にコミットします。次のトランザクションで同じ行を削除し、設定を変更し、ディレクトリの作成または上書き禁止の rename を行い、親ディレクトリを fsync してからコミットします。既存の宛先を上書きしません。
- 削除時には Dovecot を一時停止し、既存の IMAP と LMTP の書き込みを止めます。全ユーザーの IMAP 接続が切断されます。停止中の配送再試行は Postfix に任せます。稼働していた場合のみ処理後に再起動します。途中で停止した場合の再開要求は /run/mycarrier-resume に残します。
- DB のコミット前に停止すると movement 行が残ります。起動時、次の更新前、保守時に FOR UPDATE で確定を待ち、未完了のファイル操作を元に戻します。コミット済みなら行は残りません。想定外の両側のデータや欠落があれば自動上書きせずエラーを記録します。DB と両領域を保全し、journalctl と該当 UUID の状態を調査してください。
- 削除と同時に accounts 行とパスワードを物理削除します。trash には旧 UUID、アドレス、時刻だけを保存します。復元では新 UUID とパスワードを使い、既存メールとのマージはしません。旧 UUID 宛ての滞留メールが新規アカウントに配送されることもありません。
- PostgreSQL の時刻で168時間経過後は閲覧と復元を拒否します。起動時と通常30秒ごとの保守で、期限切れの実データを再帰削除し、成功後に管理行を削除します。途中で停止した削除は次回再試行します。バックアップの保存期間やストレージ媒体の残留データは別途管理してください。NTP と DB の fsync、同期コミットを有効にします。

## サービスと権限

- 本体は mycarrier ユーザーで稼働し、Web は 127.0.0.1 のみです。Dovecot のメール用 UID は mc-vmail です。管理 API 用 mc-admin と配送判定用 postfix のソケットを別ディレクトリに分けます。root 専用の制御プログラムは sudoers で許可した固定の操作だけを受け付けます。原文閲覧時は作業ディレクトリを選んだ後に mc-vmail に降格し、シンボリックリンクを追いません。
- 管理画面の「設定を反映」は生成済み接続設定のハッシュ、doveconf、postfix check と稼働状態を確認してから再読み込みします。業務データは常時 DB から読み、反映操作自体は DB や接続ファイルを書き換えません。再読み込みが失敗したらログと稼働状態を確認し、原因を解消して再実行します。
- 接続ファイルは root で deploy/configure.sh を使って生成します。変更前のファイルは /etc/mycarrier/backup.* に保存します。配備失敗時は復旧スクリプトで戻します。異常終了後は次の起動で mycarrier-repair が pending を検出して戻します。手動編集やパッケージ更新でハッシュが変わると起動前検査が拒否するので、差分を調査して再生成します。証明書のパス、待受範囲は配備時の指定です。
- メールの保存先は /var/lib/mycarrier、Web は8787が既定です。/etc/mycarrier/service.env に MC_ROOT と MC_PORT が入ります。保存先の変更にはメール移行と Dovecot 再設定も必要です。検証用途に MC_TOKEN_FILE、MC_API_SOCKET、MC_MAP_SOCKET、DATABASE_URL を指定できます。配備版はローカル peer 接続前提です。PostgreSQL への平文 TCP 接続を外部ネットワークに流さないでください。

## 日常の確認

```sh
sudo journalctl -u mycarrier -u postfix -u dovecot --since today
sudo systemctl status mycarrier postfix dovecot
sudo postqueue -p
sudo sha256sum --check /etc/mycarrier/config.sha256
sudo postmap -q example.org socketmap:unix:/run/mycarrier-map/lookup.sock:domains
sudo postmap -q sales@example.org socketmap:unix:/run/mycarrier-map/lookup.sock:aliases
```

管理トークンを交換するときは、root で同じ所有権とモードの新ファイルを作って置換し、Mycarrier を再起動します。

```sh
sudo install -g mycarrier -m640 /dev/null /etc/mycarrier/token.new
sudo sh -c 'openssl rand -hex 32 > /etc/mycarrier/token.new'
sudo mv /etc/mycarrier/token.new /etc/mycarrier/token
sudo systemctl restart mycarrier
```

## バックアップと更新

保守時間に書き込みを止め、Postfix、Dovecot、Mycarrier の停止を確認します。DB の pg_dump、live と trash、Postfix キュー、/etc/mycarrier とメールサービス設定、証明書を同じ時点で保全します。所有者とモードを保存し、暗号化と期限管理を行ってください。復旧時は同じバックアップセットと対応する PostgreSQL ロールを使い、先に Mycarrier を起動して journalctl と /api/status を確認した後、メールサービスを始動します。期限切れのゴミ箱は起動時に消去されます。

更新では変更履歴とスキーマ互換性を確認し、バイナリーを別名でインストールしてから mv で置換します。新しい unit、sudoers、制御スクリプト、設定テンプレートに変更がある場合は同時に更新し、systemctl daemon-reload を行います。初期化スクリプトの再実行は不要です。Web アセットはバイナリーに含まれます。

## DKIM 秘密鍵の取り扱い

Mycarrier は OpenSSL で鍵ペアを作成します。公開鍵と秘密鍵の登録は同一トランザクションで行います。秘密鍵は PostgreSQL の dkim_keys テーブルに暗号化されていない PKCS#8 PEM として保存されます。Dovecot の参照ビュー、Web、Unix ソケットの応答には含めません。DB、WAL、バックアップと署名ソフトに渡したファイルを秘密情報として保護してください。

署名ソフトへの受け渡しが必要な場合だけ、サーバー上で次のコマンドを実行します。ドメイン名とセレクターは画面の設定に合わせます。出力先は新規ファイルに限り、モードは0600です。

```sh
sudo install -d -o mycarrier -g mycarrier -m700 /run/mycarrier-export
sudo -u mycarrier /usr/local/bin/mycarrier export-dkim example.org news /run/mycarrier-export/news.pem
```

署名ソフトの手順に従って秘密鍵を配置し、作業用ファイルを削除してください。更新時は使用中の秘密鍵を確保し、既存の署名を検証できる期間は古い DNS レコードを残してください。Mycarrier の「鍵ペアを削除」後、新しいセレクターで作成・公開し、DNS の反映を確認してから署名ソフトを切り替えます。Mycarrier で削除した鍵はゴミ箱に入りません。外部の DNS や出力済みのファイルには影響しません。

形式の根拠は [RFC 8301 §3.2](https://www.rfc-editor.org/rfc/rfc8301#section-3.2)、[RFC 6376 §3.6.2.2](https://www.rfc-editor.org/rfc/rfc6376#section-3.6.2.2)、[RFC 1035 §3.3](https://www.rfc-editor.org/rfc/rfc1035#section-3.3) を参照してください。

## Let’s Encrypt の運用

Web とソケット API は同じ Rust 処理を通り、固定の sudo 操作だけを呼びます。ジョブは mycarrier-acme.service が実行します。申請内容の一時ファイルと直近の状態は root 専用の /run/mycarrier-acme に保存し、OS 再起動で消えます。既存証明書と更新設定は再起動後も維持されます。Certbot の管理領域は /etc/mycarrier/acme、サービスへの配備先は /etc/mycarrier/tls です。どちらも秘密鍵を含むので、バックアップのアクセス権と暗号化を徹底してください。

mycarrier-renew.timer は1日2回、ランダムな遅延を加えて更新時期を確認します。Mycarrier が管理する HTTP-01 証明書だけを対象とし、Certbot の更新判定に従います。ディストリビューション標準の certbot.timer は別の設定ディレクトリを扱います。DNS-01 と外部管理の証明書には期限を監視して手動で対応してください。

証明書反映時は管理ロックを取り、サーバー名と証明書チェーン、秘密鍵との対応、設定ファイルのハッシュを検査します。証明書と秘密鍵を世代別に保存し、両サービスのパスを更新して再読み込みします。待受設定は維持します。処理中に失敗した場合は旧設定を復元します。発行だけ成功して反映できなかったときは原因を取り除いて「証明書を取得・更新」を再実行します。更新時期が来るまで発行済み証明書を再利用します。既存のバックアップが参照する証明書を削除しないでください。

```sh
sudo systemctl list-timers mycarrier-renew.timer
sudo journalctl -u mycarrier-acme -u mycarrier-renew --since today
sudo tail -n 50 /var/log/mycarrier-certbot/letsencrypt.log
sudo sha256sum --check /etc/mycarrier/config.sha256
sudo postconf -h smtpd_tls_cert_file
sudo doveconf -h ssl_server_cert_file
```

HTTP-01 に失敗した場合は A / AAAA の転送先、TCP 80 の外部到達性、他プロセスの待受、認証局への HTTPS 接続を確認してください。DNS-01 の場合は指定された TXT を今回の値と照合してください。ログには連絡先や認証情報が含まれる可能性があります。ログをそのまま共有しないでください。

## 別環境での再現とデータの境界

| 対象 | リポジトリにある処理 | 導入環境で用意するもの |
| --- | --- | --- |
| 初期設定、管理 Web、Unix API | `src/main.rs`、`src/schema.sql`、`web/`、`deploy/install.sh` | ホスト名、公開 IP、空の DB。管理トークンは導入時に生成 |
| アカウント、配送、優先順位 | `src/manage.rs`、`src/routing.rs`、`web/app.js`、Postfix と Dovecot のテンプレート | ログイン情報、受信ルール、配送先を管理画面か API から登録 |
| ゴミ箱、復元、期限切れ | `src/storage.rs`、`src/manage.rs`、`deploy/mycarrier-control` | 同じファイルシステム上の live と trash、メール本体 |
| DNS 照合、DKIM 鍵と公開用 TXT の分割 | `src/dns.rs`、`src/dkim.rs`、`web/app.js` | ドメインごとの DNS 登録と鍵。署名ソフトの設定は別途必要 |
| メール用証明書 | `src/tls.rs`、`deploy/mycarrier-acme`、`deploy/mycarrier-activate`、更新タイマー | 証明書発行の申請、所有権の確認、ACME アカウント |
| Thunderbird | `src/autoconfig.rs`、`deploy/install-autoconfig.sh`、`deploy/mycarrier-autoconfig` | 公開側のローカル IPv4、CNAME、80・443 の転送、HTTPS 証明書 |
| 複数の待ち受けアドレス | `deploy/configure.sh`、`deploy/main.cf.in`、`deploy/dovecot.conf.in` | 標準構成の引数に SMTP 用 IPv4 と追加のクライアント用 IPv4 を指定 |

配布スクリプトは専用 Ubuntu ホストの OS ユーザー、systemd、ローカル PostgreSQL の peer 認証、標準ディレクトリを前提にしています。ネットワークインターフェース、経路制御、ファイアウォール、ルーターの転送設定、公開 DNS は OS・ネットワーク側で管理します。新規導入で空の DB を使う場合、既存アカウント、ルール、鍵、メールは引き継がれません。移行する場合はバックアップからの復元が必要です。
