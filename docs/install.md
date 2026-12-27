# インストールと初期設定

## 前提

新規の専用 Ubuntu Server 26.04、systemd、ローカル PostgreSQL 18 の標準 peer 認証、Postfix 3.10 の標準 master.cf（chroot 無効）、Dovecot 2.4.2 を想定します。インストーラーは Postfix と Dovecot を停止し、main.cf、master.cf、dovecot.conf を退避して専用設定に変更します。既存メールの移行機能はありません。別のメール環境が稼働中のホストでは実行しないでください。

パッケージ導入中に配布元の初期設定でサービスが起動することがあります。外部からの着信をファイアウォールで制限した状態で始めます。公開 IP、メールサーバーの FQDN、DNS の管理権限を準備してください。TCP 25 の制限は回線提供者にも確認します。

```sh
sudo apt update
sudo apt install -y postgresql postgresql-client postfix dovecot-core dovecot-imapd \
  dovecot-lmtpd dovecot-pgsql bind9-dnsutils ssl-cert openssl ca-certificates certbot sudo curl
sudo systemctl enable --now postgresql
```

Postfix で質問されたら「Internet Site」を選択し、サーバーの FQDN を入力します。ローカルの自己署名証明書は初期テスト専用です。

## ビルドと導入

```sh
sudo apt install -y git cargo build-essential
git clone https://github.com/JUN-SUZU/Mycarrier.git
cd Mycarrier
./scripts/build-release.sh
```

ビルド用スクリプトは Rust の診断に埋め込まれる作業ディレクトリ、ホーム、Cargo のパスを置換します。

GitHub Releases のバイナリーを使う場合はアーカイブと SHA256SUMS を同じディレクトリに保存し、`sha256sum -c SHA256SUMS` で確認後、空のディレクトリに展開します。ビルドは不要です。

以下の例示用のホスト名と IP を自分の環境に置き換えます。引数はサーバーのホスト名、期待する公開 IP の順です。IPv4 と IPv6 を含めて最大16個の IP をスペースで区切れます。NAT 環境では公開側を指定します。先に `dig +short mail.example.org A` などで確認してください。

```sh
sudo ./deploy/install.sh mail.example.org 192.0.2.10
sudo systemctl is-active mycarrier postfix dovecot postgresql
sudo curl -fsS --unix-socket /run/mycarrier/api.sock http://localhost/api/status
```

初回のみ実行します。専用 OS ユーザー mycarrier と mc-vmail、管理用グループ mc-admin、PostgreSQL ロール mycarrier と dovecot、データベース mycarrier が未使用であることが必要です。DB 初期化、ランダムな管理トークンの生成、systemd と sudoers の設定、ローカル接続設定の生成まで行います。既存の /etc/mycarrier やメール保存先がある場合は停止します。失敗時は原因をログで調査し、既存データの削除や上書きによる再実行は避けてください。

保存先と Web ポートを変更する場合は最初の実行時に指定します。保存先の親は root 所有かつ他ユーザーが書けない既存ディレクトリを使います。live と trash は renameat2 と fsync をサポートする同一のローカルファイルシステムに配置します。

```sh
sudo MC_ROOT=/srv/mycarrier MC_PORT=8788 ./deploy/install.sh mail.example.org 192.0.2.10
```

## Web 管理画面

1. サーバー上で `sudo cat /etc/mycarrier/token` を実行し、管理トークンを安全に取得します。共有チャットやバージョン管理には記録しないでください。
2. 手元の端末で `ssh -N -L 8787:127.0.0.1:8787 admin@mail.example.org` を実行します。SSH 接続先は実際のユーザー名と管理用ホストに合わせます。ブラウザーで [管理画面](http://127.0.0.1:8787/) を開きます。管理トークンはページのメモリー内だけに保持されます。
3. 「ドメインを追加」で受信ドメイン名を入力して保存します。2件目以降も同じ操作です。サーバー自身の FQDN も受信ドメインとして追加・削除できます。
4. 「アカウント」でログイン用のメールアドレスとパスワードを作成します。この時点では受信先は未設定です。
5. 「ルーティング」でルールを追加し、対象ドメイン、完全一致のアドレスまたは正規表現、配送先を設定します。postmaster 宛てのルールも用意します。テスト欄で正しい配送先と、意図しない宛先に一致しないことを確認します。
6. 「ドメイン」の「DNS を確認」で期待値を確認します。DNS の変更、逆引きの申請、DKIM 署名ソフトの設定、MTA-STS ポリシーの HTTPS 配信はそれぞれ該当するサービスで行います。TLS レポートを受け取る場合は報告用アドレスへの配送も設定します。

## DKIM 鍵の作成と登録

1. 「ドメイン」で対象の行の「DKIM 鍵」を開きます。DNS で使っていないセレクターを入力し、「鍵ペアを作成」を押します。RSA 2048 ビットの鍵ペアが作成され、公開鍵が DNS 検査の期待値になります。1ドメインにつき1組を管理します。
2. 「名前をコピー」で取得した名前に TXT レコードを **1件** 登録します。DNS 事業者側でドメイン名が自動補完される場合は、セレクターと `._domainkey` の部分だけを入力してください。
3. 複数の引用符付き文字列を受け付ける入力欄なら「分割してコピー」を使います。420文字の TXT が200文字、200文字、20文字の3行になります。各部分を別の欄に入れる場合は「この行をコピー」、自動分割される欄では「1行でコピー」を使います。後者2つは引用符を含みません。BIND のゾーンファイルに複数行で記載する場合は TXT の値全体を丸括弧で囲みます。
4. 反映後に「DNS を確認」で DKIM が一致することを確認し、署名ソフト側でも同じドメインとセレクターを指定してください。鍵の作成だけでは DNS の変更や Postfix の送信メールへの署名は行いません。[秘密鍵の受け渡しと更新](operations.md#dkim-秘密鍵の取り扱い)を参照してください。

既存の鍵を使う場合は「編集」から DNS 検査の期待値を開き、DKIM セレクターと公開鍵の TXT を保存します。引用符付きの複数行も貼り付けられます。秘密鍵は入力しないでください。外部鍵から新しい鍵へ移行する前に、既存の公開鍵の期待値を控えてから空欄に戻してください。

## Web 管理画面からの TLS 証明書取得

「サーバー」→「TLS 証明書」で、現在の発行者、有効期限、検証結果、更新方法を確認します。対象は初期設定で登録したサーバー FQDN です。管理画面は引き続き SSH トンネル経由で利用します。受信ドメイン追加のたびに証明書を取り直す必要はありません。

1. サーバー FQDN の公開 A / AAAA が実際の転送先を指すことを確認します。既定の HTTP-01 では外部 TCP 80 をこのホストの TCP 80 に転送してください。初回はポートを空けておきます。Autoconfig 導入後は nginx が認証用ファイルを配信します。管理画面を外部公開する必要はありません。
2. 「認証をテスト」を選び、HTTP-01、登録用メールアドレス、[利用規約](https://letsencrypt.org/repository/)を確認し、同意のうえテストを開始します。Let’s Encrypt のステージング環境に接続し、現在の証明書は変更しません。画面を閉じても申請は継続します。
3. テスト成功後、「証明書を取得・更新」で同じ手順を実行します。本番発行時はホスト名が証明書透明性ログに公開されます。更新時期前の管理済み証明書は再利用します。
4. 反映後、発行者と有効期限、検証結果を確認します。HTTP-01 の自動更新時にも TCP 80 への転送が必要です。発行方法を切り替えた場合は実際の更新が行われるまで以前の更新方式が残ることがあります。

DNS-01 を選ぶ場合、TCP 80 は不要です。画面に表示された名前と値の TXT レコードを DNS 事業者の画面で追加します。反映後に「TXT を確認して続行」を押します。確認できないときは、申請開始から30分の期限内に再確認します。完了後は今回の値だけを削除してください。認証テストと本番で別の値が必要になる場合があります。DNS-01 の更新は手動です。[認証方式の詳細](https://letsencrypt.org/docs/challenge-types/)と[Certbot の動作](https://eff-certbot.readthedocs.io/en/stable/using.html)も参照してください。

### 既存環境でこの機能を追加する場合

```sh
sudo apt install certbot
./scripts/build-release.sh
sudo ./deploy/install-acme.sh
sudo install -m755 target/release/mycarrier /usr/local/bin/mycarrier.new
sudo mv /usr/local/bin/mycarrier.new /usr/local/bin/mycarrier
sudo systemctl restart mycarrier
```

## メールサービスの公開

### 標準のメール接続を有効にする

メール用の信頼された TLS 証明書を取得後、サーバーのローカル IPv4 を指定します。標準構成ではメールクライアントの送信に TCP 587（認証付き STARTTLS）、受信に TCP 993（IMAP over TLS）を使います。サーバー間の SMTP は TCP 25、TCP 143 はループバック限定です。NAT 環境では 25、587、993 を同じホストに転送してください。

```sh
sudo ./deploy/configure.sh standard 192.0.2.10
sudo ss -ltn '( sport = :25 or sport = :143 or sport = :587 or sport = :993 )'
```

別のネットワークでも送受信する場合、2つ目以降にクライアント用の IPv4 アドレスを指定します。次の例では 192.0.2.10 で 25・587・993、198.51.100.10 で 587・993 を待ち受けます。追加アドレス側でも TLS と認証が必要です。クライアントでは証明書に一致するホスト名を使用し、必要に応じて LAN 内の DNS でその名前を LAN 側のアドレスに解決させます。

```sh
sudo ./deploy/configure.sh standard 192.0.2.10 198.51.100.10
```

追加アドレスを外すには、残すアドレスだけを指定して再実行します。現在のメール用証明書と鍵を引き継ぎ、Postfix と Dovecot を再読み込みします。SMTP 受信の待ち受けアドレスを変更する場合は再起動します。アドレスが未割当の場合や証明書を検証できない場合は公開しません。全ポートをローカル限定に戻すには `sudo ./deploy/configure.sh standard loopback-only` を実行します。

### 特定の IPv4 アドレスで SMTP 受信を有効にする

`ip -4 address` でホストに割り当てられたアドレスを確認します。以下の例を実際の待受アドレスに置き換えてください。NAT 環境では TCP 25 の転送先となるローカルアドレスを指定します。

```sh
sudo ./deploy/configure.sh smtp-only 192.0.2.10
sudo ss -ltn '( sport = :25 or sport = :587 )'
```

Postfix だけを再起動し、TCP 25 を指定アドレスとループバックで、TCP 587 をループバックだけで待ち受けます。TLS 証明書と Dovecot の設定は維持します。すでに 993 を公開している場合はそのまま残ります。SMTP 受信をローカルに戻すには `sudo ./deploy/configure.sh smtp-only loopback-only` を実行します。

### 全インターフェースでメールサービスを公開する

**証明書の取得だけではメールの待受範囲は変わりません。** 全インターフェースで SMTP、Submission、IMAP を公開する場合に限り、ファイアウォールを設定して以下を実行します。Web で取得した証明書をそのまま使う例です。

```sh
sudo ./deploy/configure.sh public "$(sudo postconf -h smtpd_tls_cert_file)" "$(sudo postconf -h smtpd_tls_key_file)"
```

外部で管理する証明書を使う場合は、次の例のパスを実際のものに置き換えます。

秘密鍵は root だけが読めるようにします。

```sh
sudo ./deploy/configure.sh public /etc/letsencrypt/live/mail.example.org/fullchain.pem \
  /etc/letsencrypt/live/mail.example.org/privkey.pem
sudo ss -ltnp
```

この操作はメールサービスを再起動します。証明書のホスト名・期限・鍵の対応を検査します。証明書チェーンの信頼性は別途確認してください。TCP 25 は SMTP と任意の STARTTLS、587 は認証付き STARTTLS、993 は IMAPS、143 はループバック限定です。必要なポートだけを開放します。メールクライアントのユーザー名はログインアドレス全体です。管理ポートは公開しません。外部管理の証明書を更新した後は管理画面の「サーバー」から設定を反映します。

ローカルに戻す場合は `sudo ./deploy/configure.sh local /etc/dovecot/private/dovecot.pem /etc/dovecot/private/dovecot.key` を実行します。サービスの接続設定を再生成する間にアカウントの削除や復元を実行しないでください。

## Thunderbird Autoconfig

専用 Ubuntu ホストで Mycarrier のメール用証明書を Let’s Encrypt 本番環境から取得した後に導入します。メール用と同じ ACME アカウントで各ドメインの `autoconfig` 用証明書を個別に申請します。発行したホスト名は証明書透明性ログで公開されます。既存の Web サーバーがある場合、以下の専用構成の導入は避け、[公開用ソケット](api.md#thunderbird-autoconfig) に必要な経路だけを転送してください。

1. 「ドメイン」に対象を登録し、「DNS を確認」の Autoconfig 行に従い、例として `autoconfig.example.org. CNAME mail.example.org.` を設定します。サブドメインにも個別に CNAME を登録してください。
2. TCP 80 と 443 をサーバーの指定 IPv4 に転送します。この構成は IPv4 専用です。AAAA を公開する場合は IPv6 経由でも同じ応答を返せるようにします。
3. 新規に nginx を導入する場合は配布版の既定サイトを無効にします。既存の Mycarrier を更新する場合は最新のバイナリーを `/usr/local/bin/mycarrier` に入れ替えてください。例の IP はサーバーに割り当てられた待受アドレスに変更します。

```sh
sudo systemctl mask --runtime nginx.service
sudo apt install nginx
sudo unlink /etc/nginx/sites-enabled/default
sudo systemctl unmask --runtime nginx.service
sudo ./deploy/install-autoconfig.sh 192.0.2.10
sudo systemctl status mycarrier-autoconfig.timer
curl -fsS https://autoconfig.example.org/mail/config-v1.1.xml
```

4. 追加のドメインは登録と CNAME の設定だけで利用できます。通常は次の15分ごとの確認時に HTTPS 証明書を取得します。すぐに確認するには `sudo systemctl start mycarrier-autoconfig.service` を実行します。発行に失敗した場合、再申請まで約12時間待ちます。`sudo journalctl -u mycarrier-autoconfig.service` で確認してください。削除したドメインでは直ちに XML の応答が止まり、次の同期で nginx のホスト設定が外れます。発行済み証明書は Certbot の管理領域に残り、以後の自動更新から外れます。
5. Thunderbird でメールアドレスとパスワードを入力します。受信は IMAP 993（SSL/TLS）、送信は SMTP 587（STARTTLS）です。両方ともユーザー名はログインアドレス全体です。受信用の別名を入力したときは、手動設定で両方のユーザー名を修正してください。外部から利用するには 993 と 587 の待受と転送も必要です。Autoconfig の導入ではメールサービスの待受範囲は変わりません。


配布物に含まれる疎通テストは、接続先ホスト名に続けて1つ以上のメールドメインを指定します。HTTPS の XML、管理 API の非公開、IMAP と SMTP の TLS 証明書および認証方式を検査します。ログインとメール送信は行いません。

```sh
python3 tests/check-autoconfig.py mail.example.org example.org mail.example.org
```
