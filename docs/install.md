# インストールと初期設定

## 前提

新規の専用 Ubuntu Server 26.04、systemd、ローカル PostgreSQL 18 の標準 peer 認証、Postfix 3.10 の標準 master.cf（chroot 無効）、Dovecot 2.4.2 を想定します。インストーラーは Postfix と Dovecot を停止し、main.cf、master.cf、dovecot.conf を退避して専用設定に変更します。既存メールの移行機能はありません。別のメール環境が稼働中のホストでは実行しないでください。

パッケージ導入中に配布元の初期設定でサービスが起動することがあります。外部からの着信をファイアウォールで制限した状態で始めます。公開 IP、メールサーバーの FQDN、DNS の管理権限を準備してください。TCP 25 の制限は回線提供者にも確認します。

```sh
sudo apt update
sudo apt install -y postgresql postgresql-client postfix dovecot-core dovecot-imapd \
  dovecot-lmtpd dovecot-pgsql bind9-dnsutils ssl-cert openssl sudo curl
sudo systemctl enable --now postgresql
```

Postfix で質問されたら「Internet Site」を選択し、サーバーの FQDN を入力します。ローカルの自己署名証明書は初期テスト専用です。

## ビルドと導入

```sh
sudo apt install -y git cargo build-essential
git clone https://github.com/JUN-SUZU/Mycarrier.git
cd Mycarrier
cargo build --release --locked
```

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

## TLS と公開

インストール直後は Web、SMTP、Submission、IMAP をループバックだけで待ち受けます。ローカルで DNS、ルーティング、認証をテストし、サーバー FQDN に有効な証明書一式と秘密鍵を root が読めるパスに用意します。鍵は一般ユーザーから読めないようにします。公開切り替えは次のコマンドです。

```sh
sudo ./deploy/configure.sh public /etc/letsencrypt/live/mail.example.org/fullchain.pem \
  /etc/letsencrypt/live/mail.example.org/privkey.pem
sudo ss -ltnp
```

この操作はメールサービスを再起動します。証明書のホスト名・期限・鍵の対応を検査します。証明書チェーンの信頼性は別途確認してください。TCP 25 は SMTP と任意の STARTTLS、587 は認証付き STARTTLS、993 は IMAPS、143 は IMAP STARTTLS 用です。必要なポートだけを開放します。メールクライアントのユーザー名はログインアドレス全体です。管理ポートは公開しません。証明書更新後は管理画面の「サーバー」から設定を反映します。

ローカルに戻す場合は `sudo ./deploy/configure.sh local /etc/dovecot/private/dovecot.pem /etc/dovecot/private/dovecot.key` を実行します。サービスの接続設定を再生成する間にアカウントの削除や復元を実行しないでください。
