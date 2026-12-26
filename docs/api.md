# Mycarrier HTTP/JSON API

## 接続と認可

既定の `/run/mycarrier/api.sock` に Unix stream socket で接続し、HTTP/1.1 を送信します。本文は UTF-8 の JSON です。ソケットの所有者は mycarrier、グループは mc-admin、モードは 0660 です。親ディレクトリは 2750 です。root または管理を任せるアカウントだけを mc-admin に所属させます。グループへの参加は `sudo usermod -aG mc-admin USER` の後、再ログインで有効になります。ゴミ箱のメール原文閲覧も含む全権限です。

Unix ソケットでは追加の認証ヘッダーは不要です。127.0.0.1 の Web 版では同じ API の全リクエストに `Authorization: Bearer 管理トークン` が必要です。メールアカウントのパスワードでは管理操作はできません。

## 更新手順

まず GET /api/state の ETag を取得します。変更時は二重引用符を含めて If-Match に渡します。更新が競合すると 412 が返ります。再取得して自分の変更と競合していないことを確認してください。各作成・復元は 200 と `{"id":"UUID","version":2}`、変更・削除・並べ替え・反映は 200 と `{"version":3}` を返します。反映操作は version を増やしません。1 リクエストの上限は 256 KiB です。

```sh
socket=/run/mycarrier/api.sock
url=http://localhost/api
etag=$(sudo curl -fsS --unix-socket "$socket" -D - -o /dev/null "$url/state" |
  awk 'tolower($1)=="etag:" {gsub(/\r/,"",$2); print $2}')
sudo curl --fail-with-body --unix-socket "$socket" -H "If-Match: $etag" \
  -H 'Content-Type: application/json' -d '{"name":"example.org"}' "$url/domains"
sudo curl -fsS --unix-socket "$socket" "$url/state"
sudo curl -fsS --unix-socket "$socket" -H 'Content-Type: application/json' \
  -d '{"address":"sales@example.org"}' "$url/test"
```

## 一覧

パスの先頭はすべて `/api` です。ID はハイフン付き小文字 UUID、offset は0以上の整数です。POST /test と GET には If-Match は不要です。

| メソッド | パス | 入力と動作 |
|---|---|---|
| GET | /state | バージョンと設定全体。パスワード、ハッシュは含みません |
| GET | /status | postfix、dovecot、postgresql、storage、standalone の真偽値。DB 接続失敗時は 503 |
| POST | /accounts | email と password |
| PUT | /accounts/{id} | email 必須。password 省略時は変更しません |
| DELETE | /accounts/{id} | 設定を削除し、メールをゴミ箱へ移動 |
| POST | /domains | name と任意の dns |
| PUT | /domains/{id} | name と任意の dns で置換。dns 省略時は生成済み DKIM 鍵の項目を除き既定値に戻ります |
| DELETE | /domains/{id} | 受信ドメインを削除 |
| POST | /domains/{id}/dkim | `{"selector":"news"}` で RSA 2048 ビット鍵ペアを生成 |
| DELETE | /domains/{id}/dkim | 生成した鍵ペアとセレクターを削除。外部鍵の場合は404 |
| GET | /domains/{id}/dns | DNS の期待値、現在値、判定結果の配列 |
| POST | /rules | ルールを最後に追加 |
| PUT | /rules/{id} | 順位を維持したままルール全体を置換 |
| DELETE | /rules/{id} | ルールとその配送先の関連付けを削除 |
| PUT | /rules/order | `{"ids":["UUID1","UUID2"]}`。全ルールの ID を優先順に1回ずつ指定 |
| POST | /test | `{"address":"sales@example.org"}`。実メールは送信しません |
| GET | /trash/{id}/messages/{offset} | ゴミ箱内のメール原文の先頭を閲覧。0件目から最大20件ずつ |
| POST | /trash/{id}/restore | email と password。未使用のアドレスで新規アカウントとして復元 |
| GET | /tls | メールサーバーの証明書と直近の認証処理の状態 |
| POST | /tls/start | Let’s Encrypt の認証テストまたは本番の取得・更新を開始 |
| POST | /tls/confirm | DNS-01 の TXT を照会して認証を続行 |
| POST | /tls/cancel | TXT 登録待ちの申請を中止 |
| POST | /apply | 本文なし。サービス設定の検査と再読み込み |

### state の例

```json
{
  "version": 4,
  "server": {"hostname":"mail.example.org","ips":["192.0.2.10"]},
  "accounts": [{"id":"a5de31a0-bec3-40d8-b07b-4bca8d1ccad0","email":"team@login.example"}],
  "domains": [{"id":"61df68cd-7911-40a8-89eb-434222a416cc","name":"example.org","dkim_managed":false,
    "dns":{"selector":"","dkim":"","spf":"","dmarc":"","sts_id":"","tlsrpt":""}}],
  "rules": [{
    "id":"95ec41b3-dc58-41d9-92be-d66389047907","priority":1,
    "domain_id":"61df68cd-7911-40a8-89eb-434222a416cc",
    "kind":"exact","pattern":"sales@example.org",
    "targets":["a5de31a0-bec3-40d8-b07b-4bca8d1ccad0"]
  }],
  "trash": []
}
```

### アカウントとゴミ箱

入力例は `{"email":"team@login.example","password":"<ランダムな長いパスワード>"}` です。パスワードは12〜256バイトで、改行と NUL を含めません。機密情報をコマンドラインや履歴に残さないよう、標準入力などを使用します。ログインアドレスのドメインは受信ドメインに登録する必要がありません。

アドレスは小文字化されます。ローカル部は英数字とピリオド、ハイフン、アンダースコア、プラスに対応し、先頭・末尾・連続のピリオドは禁止です。ローカル部64バイト、全体254バイトまでです。国際化ドメインは Punycode を使います。mailbox.invalid は予約されています。

trash の各要素は id、email、deleted_at、expires_at です。日時はタイムゾーン付き ISO 8601 です。閲覧結果は `{"total":1,"messages":[{"folder":"INBOX","name":"...","size":120,"preview":"Subject: ..."}]}` です。Maildir 内のファイルパス降順で、各原文の先頭8192バイトを UTF-8 に変換します。MIME は展開しません。復元で以前のパスワードと配送ルールは復活しません。

### ルール

```json
{
  "domain_id":"61df68cd-7911-40a8-89eb-434222a416cc",
  "kind":"regex",
  "pattern":"sales[0-9]+@example\\.org",
  "targets":["a5de31a0-bec3-40d8-b07b-4bca8d1ccad0"]
}
```

kind は exact または regex です。exact は指定したドメインの受信アドレスです。regex は Rust regex 構文、1〜512バイトで、指定ドメイン内の小文字のアドレス全体に照合します。後方参照と先読み・後読みは使えません。targets は存在するアカウントの ID を重複なく1〜50件指定します。全ドメイン共通の順序で、priority の小さい順に評価し、最初の一致だけを返します。番号は欠番があっても構いません。

配送テスト結果は `{"address":"sales@example.org","match":{"rule_id":"UUID","targets":["UUID"]}}`、該当なしは match が null です。

### ドメインと DNS

最小入力は `{"name":"example.org"}` です。dns オブジェクトはすべて任意の文字列です。空文字は既定値を表します。DNS 照会結果の各要素は label、name、type、expected（配列）、actual（配列または null）、status を持ちます。

| label | 照会対象 | 既定の期待値と dns キー |
|---|---|---|
| MX | 受信ドメイン | 優先度10、server.hostname |
| A / AAAA | server.hostname | server.ips のうち該当する IP 群。未指定の種類は登録なし |
| PTR | 各 IP の逆引き | server.hostname |
| SPF | 受信ドメイン | spf、`v=spf1 mx -all` |
| DKIM | selector._domainkey.ドメイン | selector は default。dkim に `v=DKIM1; k=rsa; p=...` のような公開鍵 TXT 全文 |
| DMARC | _dmarc.ドメイン | dmarc、`v=DMARC1; p=none` |
| MTA-STS | _mta-sts.ドメイン | `v=STSv1; id=1`、sts_id は英数字32文字以内 |
| TLS-RPT | _smtp._tls.ドメイン | tlsrpt、`v=TLSRPTv1; rua=mailto:tlsrpt@ドメイン` |

status は ok（一致）、optional（期待値も登録もない）、missing（未登録）、mismatch（不一致）、unverified（DKIM の公開鍵があり照合用の期待値が未設定）、error（照会失敗）です。TXT は分割文字列を連結して比較します。同じ意味でも表記が違えば不一致になる場合があります。鍵の期待値未設定時は p の形式を簡易検査します。署名検証、SPF の送信可否や HTTPS ポリシーの評価は行いません。

### DKIM

生成・削除には If-Match が必要です。selector は1〜63文字の英数字とハイフンで、先頭と末尾にはハイフンを使えません。小文字に正規化します。既に公開鍵の期待値がある場合は409を返します。生成済みのセレクターと公開鍵は通常のドメイン更新で省略しても維持され、別の値を指定すると409になります。ドメインを削除するとその秘密鍵も削除されます。

POST の成功応答は version、ドメインの id、dkim_record を含みます。GET /state の各ドメインには dkim_managed（生成済みかどうか）があり、公開鍵設定済みなら外部鍵にも dkim_record が付きます。秘密鍵は HTTP API から取得できません。

| dkim_record の項目 | 値 |
|---|---|
| name | TXT の名前。例は `news._domainkey.example.org` |
| parts | 引用符なしの文字列配列。各要素は最大200文字。空文字で結合した値が dns.dkim |
| multiline | 各要素を二重引用符で囲み LF で連結した文字列。1件の TXT レコードに使用 |

dns.dkim の手動登録では、1行の TXT 全文と、各部分を二重引用符で囲んだ複数行を受け付けます。各部分は255バイト以内です。保存時に結合します。

### TLS 証明書

`POST /api/tls/start` の入力例です。

```json
{"mode":"test","challenge":"http","email":"ops@example.org","agree":true}
```

mode は test（ステージングでの認証テスト）か issue（本番取得・更新と反映）、challenge は http（HTTP-01）か dns（手動 DNS-01）です。email はアカウント登録用で、既存のアカウント連絡先の変更には使いません。agree は管理者が [Let’s Encrypt の規約](https://letsencrypt.org/repository/) を確認し、同意した場合にだけ true を送ります。ホスト名はサーバー設定に固定です。

3つの POST は If-Match 必須で、受理時に 200 と `{"version":4,"tls":{...}}` を返します。version は変わりません。処理は非同期です。成功判定には GET /api/tls の phase を使ってください。応答には hostname、ready、job（実行ごとの UUID）、mode（自動更新では renew）、challenge、phase、dns、certificate が含まれます。起動後に処理がなければ job、mode、challenge は null です。検証用の standalone モードは ready=false、phase=disabled です。

| phase | 意味 |
|---|---|
| idle | 待機中 |
| starting、authorizing、validating、deploying、cancelling | 開始、認証、TXT 確認後の認証、反映、中止の処理中 |
| dns_wait | dns.name と dns.value を TXT に登録後、confirm または cancel に `{"job":"現在のUUID"}` を送信 |
| tested | テスト成功。証明書は変更なし |
| installed | 本番取得または更新判定と反映が完了。既存証明書を再利用した場合を含む |
| cancelled、timed_out、interrupted | 中止、TXT 待ち期限超過、サービス停止などによる中断 |
| authorization_failed、rate_limited、port_busy、deployment_failed | 認証・取得失敗、回数制限、ポート使用中、反映失敗 |

dns は登録待ち以外では null です。証明書の情報は certificate.issuer（発行者）、expires_at（UTC）、trusted（ホスト名・信頼チェーン検証）、expiring（期限まで30日以内）、method（http / dns / external）、auto_renew（自動更新が有効）です。秘密鍵とアカウント情報は返しません。実行中の二重申請、古い job、未反映の TXT は 409 です。認証失敗時は[運用手順](operations.md)を確認してください。

### エラー

通常は `{"error":"説明"}` を返します。400 は不正入力、401 は Web 認証失敗、404 は対象なし、409 は重複・参照中・移動先の衝突、410 は期限切れまたはゴミ箱に対象なし、412 はバージョン競合、413 は本文超過、428 は If-Match 不備、429 は DNS 同時実行上限、503 は DB・ファイル操作・サービス制御などの障害です。HTTP 層でのリクエスト拒否ではプレーンテキストが返る場合があります。503 やタイムアウトの場合はコミット済みの可能性があります。再試行前に state と status を確認してください。

### Thunderbird Autoconfig

[Thunderbird の自動設定](https://www.bucksch.org/1/projects/thunderbird/autoconfiguration/) 用の公開 HTTP エンドポイントです。`MC_AUTOCONFIG_SOCKET` に Unix ソケットのパスを指定した場合のみ有効になります。標準の導入先は `/run/mycarrier-web/public.sock` で、nginx からこのソケットにリクエストの Host を渡します。管理ソケットや管理用 TCP ポートへの転送は行わないでください。

| Host | HTTP メソッドとパス |
| --- | --- |
| autoconfig.example.org | `GET /mail/config-v1.1.xml` |
| example.org | `GET /.well-known/autoconfig/mail/config-v1.1.xml` |

どちらも登録された example.org に対して `application/xml` の clientConfig 1.1 を返します。後者はドメイン自身の Web サーバーに届きます。標準構成ではメールサーバーのホスト名も受信ドメインに登録されている場合、そのホスト名でも後者を HTTPS で配信します。外部サイトに向いたドメインは前者を利用します。

認証は不要です。任意のクエリー `emailaddress` は無視します。ユーザー名には Thunderbird が置き換える `%EMAILADDRESS%` を返し、アカウントや配送ルールの検索は行いません。未登録のドメインには 404、DB 利用不可時には 503 を返します。HTTPS では対象ホストの証明書が設定されるまで TLS 接続が拒否される場合があります。

管理 API の `GET /api/domains/{id}/dns` は `label` が `Autoconfig`、`type` が `CNAME` の検査結果を含みます。これは DNS の照合結果です。証明書とメール接続の疎通は別途確認してください。
