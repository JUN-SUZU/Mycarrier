'use strict';
const $ = s => document.querySelector(s);
const esc = value => String(value ?? '').replace(/[&<>"']/g, c =>
  ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const paths = {
  home:'M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z',
  accounts:'M16 21v-2a6 6 0 0 0-12 0v2 M14 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0 M18 5q6 3 0 6 M18 14q4 2 3 7',
  rules:'M4 4v12q0 3 3 3h13l-3-3m0 6 3-3 M4 12l6-6h10l-3-3m0 6 3-3',
  domains:'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0 M2 12h20 M12 2q-9 10 0 20 9-10 0-20',
  trash:'M3 6h18 M6 6l1 15h10l1-15 M9 6V3h6v3 M10 10v7m4-7v7',
  server:'M3 3h18v7H3z M3 14h18v7H3z M7 6v1m0 10v1',
  logout:'M11 4H4v16h7 M10 12h11l-4-4m0 8 4-4',
  refresh:'M20 10a8 8 0 1 0-2 8 M20 4v6h-6',
};
const icon = k => `<svg viewBox="0 0 24 24" aria-hidden="true"><path d="${paths[k]}"/></svg>`;
const pages = {home:'概要',accounts:'アカウント',rules:'ルーティング',domains:'ドメイン',trash:'ゴミ箱の管理',server:'サーバー'};
const labels = {accounts:'アカウント',domains:'ドメイン',rules:'ルール'};
const dialog = $('dialog');
dialog.addEventListener('close',()=>{if(!dialog.open) {$('#fields').replaceChildren();save=null;}});
let state, statusData, token = '', page, save, pending = false, timer;
$('nav').innerHTML = Object.entries(pages).map(([k,v])=>`<a href="#${k}">${icon(k)}${v}</a>`).join('');
$('#logout').insertAdjacentHTML('afterbegin',icon('logout'));
$('header button').insertAdjacentHTML('afterbegin',icon('refresh'));

async function api(path, method='GET', data) {
  const headers = {Authorization:'Bearer '+token,'Content-Type':'application/json'};
  if(method!=='GET') headers['If-Match'] = '"'+state.version+'"';
  const res = await fetch('/api/'+path,{method,headers,body:JSON.stringify(data)});
  if(res.status===401) logout();
  if(res.status===412) {dialog.close(); await refresh();}
  const result = await res.json().catch(()=>({error:'応答を処理できません'}));
  if(!res.ok) throw Error(result.error);
  return result;
}
function notify(text) {
  const n = $('#notice');
  n.textContent = text;
  n.hidden = false;
  clearTimeout(timer);
  timer = setTimeout(()=>n.hidden=true,4500);
}
function logout() {
  clearTimeout(tlsTimer);
  token = '';
  dialog.close();
  $('#shell').hidden = true;
  $('#gate').hidden = false;
  $('#page').replaceChildren();
  $('#login').reset();
  $('#token').focus();
}
async function refresh(){
  const [s,t] = await Promise.all([api('state'),api('status')]);
  state = s; statusData = t;
  $('#host').innerHTML = icon('server')+esc(s.server.hostname);
  draw();
}
$('#login').onsubmit = async e=>{
  e.preventDefault();
  token = $('#token').value.trim();
  try {
    await refresh();
    $('#token').value = '';
    $('#loginError').textContent = '';
    $('#gate').hidden = true;
    $('#shell').hidden = false;
  } catch(err){$('#loginError').textContent = err.message;}
};
window.onhashchange = ()=>{if(token && state) draw();};
function btn(op,text,id='',css='',disabled=false) {
  return `<button type="button" data-op="${op}" data-id="${esc(id)}" class="${css}" ${disabled?'disabled':''}>${text}</button>`;
}
const actions = id=>btn('edit','編集',id)+btn('delete','削除',id,'danger');
const add = k=>btn('new','＋ '+labels[k]+'を追加',k,'primary');
const tag = (s,cls='')=>`<span class="tag ${cls}">${esc(s)}</span>`;
const when = date=>new Date(date).toLocaleString('ja-JP');
function table(headers,rows,empty='登録されていません'){
  if(!rows.length) return `<div class="empty">${empty}</div>`;
  return `<div class="scroll"><table><thead><tr>${headers.map(h=>`<th>${h}</th>`).join('')}</tr></thead><tbody>${rows.map((r,i)=>`<tr data-index="${i}">${r.map(c=>`<td>${c}</td>`).join('')}</tr>`).join('')}</tbody></table></div>`;
}
function title(description,action=''){
  return `<div class="row title"><div><h1>${pages[page]}</h1><p>${description}</p></div>${action}</div>`;
}
function domains(){
  return table(['ドメイン名','配送ルール','操作'],state.domains.map(d=>[
    esc(d.name),state.rules.filter(r=>r.domain_id===d.id).length+' 件',
    btn('dkim','DKIM 鍵',d.id)+btn('dns','DNS を確認',d.id)+(page==='domains'?actions(d.id):'')
  ]),'ドメイン名を入力して最初の受信ドメインを追加してください');
}
function services(){
  const v = {postfix:'Postfix',dovecot:'Dovecot',postgresql:'PostgreSQL',storage:'メールデータ'};
  const items = Object.entries(v).map(([k,n])=>`<span>${n}　${statusData[k]?tag('正常','good'):tag('要確認','bad')}</span>`);
  return `<div class="panel pad"><div class="tools">${items.join('　')}</div></div>`;
}
const byId = (k,id)=>state[k].find(v=>v.id===id);
const recipients = ids=>ids.map(id=>esc(byId('accounts',id)?.email || '再読み込みが必要です')).join('<br>');
function draw(){
  page = Object.hasOwn(pages,location.hash.slice(1)) ? location.hash.slice(1) : 'home';
  document.querySelectorAll('nav a').forEach(a=>a.classList.toggle('on',a.hash==='#'+page));
  const {domains:ds,accounts,rules,trash,server} = state;
  let html;
  switch(page){
    case 'home':
      html = title('メールサーバーの稼働状況と受信設定',add('domains'))+
      `<div class="tiles">${['domains','accounts','rules'].map(k=>btn('go',`${icon(k)}<span>${k==='rules'?'配送ルール':labels[k]}</span><b>${state[k].length}</b>`,k,'tile')).join('')}</div>`+
      services()+`<section class="panel"><div class="row"><h2>受信ドメイン</h2>${btn('go','すべて管理 →','domains')}</div>${domains()}</section>`;
      break;
    case 'domains':
      html = title('共通の MX は '+esc(server.hostname)+' です。追加したドメインはすぐに利用できます。',add(page))+
        `<section class="panel">${domains()}</section>`;
      break;
    case 'accounts':
      html = title('ログイン用アドレスと受信アドレスは独立しています。',add(page))+
        `<section class="panel">${table(['ログインアドレス','配送ルール','操作'],accounts.map(a=>[
          esc(a.email),rules.filter(r=>r.targets.includes(a.id)).length+' 件',actions(a.id)
        ]))}</section>`;
      break;
    case 'rules':
      html = title('ドラッグまたは矢印で並べ替えます。上から最初に一致したルールだけを適用します。',add(page))+
        `<form id="test" class="panel pad"><h2>ルーティングテスト</h2><p>メールを送信せずに、受信アドレスから配送先を確認できます。</p>
        <div class="tools"><input aria-label="受信アドレス" type="email" required placeholder="info@${esc(ds[0]?.name||'example.org')}"><button>テスト実行</button></div><div id="testResult" role="status"></div></form>
        <section class="panel">${table(['優先順位','受信アドレス / パターン','配送先','操作'],rules.map((r,i)=>[
          `<span class="grip" draggable="true">⠿</span>${i+1}`,
          `${esc(r.pattern)}<br><small>${r.kind==='exact'?'完全一致':'正規表現'} · ${esc(byId('domains',r.domain_id).name)}</small>`,
          recipients(r.targets),btn('up','↑',i,'',!i)+btn('down','↓',i,'',i===rules.length-1)+actions(r.id)
        ]))}</section>`;
      break;
    case 'trash':
      html = title('削除から7日後に完全消去されます。復元すると新しいログインアカウントが作成されます。')+
        `<section class="panel">${table(['旧アドレス / 識別子','削除日時','消去予定','操作'],trash.map(t=>[
          esc(t.email)+'<br><small>'+esc(t.id)+'</small>',when(t.deleted_at),when(t.expires_at),
          btn('browse','閲覧',t.id)+btn('restore','復元',t.id)
        ]),'ゴミ箱は空です')}</section>`;
      break;
    case 'server':
      html = title('サービスの状態と共通設定')+services()+
        `<section id="tls" class="panel pad">証明書を確認しています…</section><section class="panel pad"><h2>メールサーバー</h2><p>${esc(server.hostname)}　${esc(server.ips.join(' / '))}</p><h2>接続設定の検証と再読み込み</h2><p>アカウント、ドメイン、ルールは保存時に反映されます。Postfix と Dovecot の接続設定を検証して両サービスに再読み込みさせます。</p>${btn('apply','設定を反映','','primary',statusData.standalone)}</section>`;
  }
  $('#page').innerHTML=html;
  if(page==='rules') bindRules();
  clearTimeout(tlsTimer);
  if(page==='server') loadTls();
}
const tlsPhases={
  starting:'申請を開始しています…',
  authorizing:'Let’s Encrypt でドメインを認証しています…',
  dns_wait:'DNS に次の TXT レコードを登録してから、30分以内に認証を続けてください。',
  validating:'TXT を確認しました。認証結果を待っています…',
  deploying:'証明書を検証し、Postfix と Dovecot に反映しています…',
  cancelling:'認証を中止しています…',
  cancelled:'認証を中止しました。',
  tested:'テストに成功しました。本番証明書を取得するには「証明書を取得・更新」を選んでください。',
  installed:'取得・更新の確認と反映が完了しました。',
  timed_out:'DNS 認証の待ち時間を超えました。再申請してください。',
  interrupted:'認証処理が停止しました。サーバーログを確認してください。',
  rate_limited:'発行回数の制限に達しました。再試行可能な時刻をサーバーログで確認してください。',
  port_busy:'TCP 80 は他のサービスが使用中です。DNS 認証も利用できます。',
  authorization_failed:'認証または取得に失敗しました。DNS、外部からの到達性、Certbot のログを確認してください。',
  deployment_failed:'証明書の反映に失敗しました。メール設定とサービスのログを確認し、原因の解消後に再実行してください。'
};
let tlsTimer;
async function loadTls(){
  clearTimeout(tlsTimer);
  const card=$('#tls');
  if(!card||!token) return;
  try{
    const info=await api('tls');
    if(!card.isConnected) return;
    const {phase,certificate:c,dns}=info;
    const busy=['starting','authorizing','validating','deploying','cancelling','dns_wait'].includes(phase);
    const stateText=tlsPhases[phase]||'';
    const method=c?.method==='external'?'管理対象外':c?.auto_renew?'自動更新あり':'手動更新';
    card.innerHTML=`<div class="tools"><h2>TLS 証明書</h2>${c?.trusted?tag('検証済み','good'):tag('信頼性または名前を要確認','bad')}${c?.expiring?tag('有効期限まで30日以内','bad'):''}</div>
      <p>${esc(info.hostname||state.server.hostname)} · Postfix / Dovecot</p>
      <dl class="tlsInfo"><div><dt>発行者</dt><dd>${esc(c?.issuer||'不明')}</dd></div>
        <div><dt>有効期限</dt><dd>${c?.expires_at?when(c.expires_at.replace(' ','T')):'不明'}</dd></div>
        <div><dt>更新方法</dt><dd>${method}</dd></div></dl>
      <h3>Let’s Encrypt</h3>
      <p role="status">${esc(stateText||'メールサーバーのホスト名で認証し、証明書を取得します。')}</p>`;
    if(!info.ready){
      card.insertAdjacentHTML('beforeend','<p>この環境では証明書の申請が無効です。Certbot と管理サービスを確認してください。</p>');
    } else if(dns){
      card.insertAdjacentHTML('beforeend',`<label>TXT レコード名<input readonly value="${esc(dns.name)}"></label>
        <label>TXT 値<input readonly value="${esc(dns.value)}"></label>
        <div class="tools">${btn('tls-confirm','TXT を確認して続行',info.job,'primary')}${btn('tls-cancel','中止',info.job)}</div>`);
      card.querySelectorAll('input').forEach(input=>input.onclick=()=>input.select());
    } else if(!busy){
      card.insertAdjacentHTML('beforeend',`<div class="tools">${btn('tls-request','認証をテスト','test')}${btn('tls-request','証明書を取得・更新','issue','primary')}</div>`);
    }
    if(info.challenge==='dns' && !busy) card.insertAdjacentHTML('beforeend','<p>今回の認証用 TXT は削除できます。</p>');
    if(busy) tlsTimer=setTimeout(loadTls,phase==='dns_wait'?12000:3000);
  }catch(err){
    card.textContent=err.message;
  }
}
async function tlsAction(action,data){
  if(pending) return;
  pending=true;
  $('#submit').disabled=true;
  try{
    await api('tls/'+action,'POST',data);
    dialog.close();
    await loadTls();
  }finally{pending=false;$('#submit').disabled=false;}
}
function requestTls(mode){
  const test=mode==='test';
  show(test?'Let’s Encrypt 認証テスト':'証明書の取得・更新',
    `<p><strong>${esc(state.server.hostname)}</strong></p>
    <p>${test?'ステージング環境で試します。現在の証明書は変更しません。':'本番環境に申請します。証明書の発行時にはホスト名が公開ログに記録されます。更新時期前の証明書は再利用します。'}</p>
    <label>認証方式<select name="challenge"><option value="http">HTTP-01（自動更新）</option><option value="dns">DNS-01（手動更新）</option></select></label>
    <p id="tlsHint"></p>`+
    field('email','ACME アカウント登録用メールアドレス','','email')+
    `<label><input type="checkbox" required name="agree"> <a href="https://letsencrypt.org/repository/" target="_blank" rel="noopener noreferrer">Let’s Encrypt 利用規約</a> に同意します</label>
    <small>メールサービスの待受アドレスと管理画面の公開範囲は変更しません。</small>`,
    f=>tlsAction('start',{mode,challenge:f.get('challenge'),email:f.get('email'),agree:f.has('agree')}),
    test?'テスト開始':'取得してメールサービスに反映');
  const choice=$('[name=challenge]');
  choice.onchange=()=>$('#tlsHint').textContent=choice.value==='http'
    ?'認証と更新には外部から TCP 80 への転送が必要です。Autoconfig 導入時は nginx 経由で認証します。'
    :'申請後に表示する TXT を DNS に手動登録してください。更新時も同じ作業が必要です。';
  choice.onchange();
}
function bindRules(){
  $('#test').onsubmit=async e=>{
    e.preventDefault();
    const out=$('#testResult');
    try {
      const {match}=await api('test','POST',{address:$('#test input').value});
      out.innerHTML=match?`${tag('一致','good')}　${esc(byId('rules',match.rule_id)?.pattern)}<br>${recipients(match.targets)}`:tag('配送先なし','bad');
    }catch(err){out.textContent=err.message;}
  };
  let from;
  document.querySelectorAll('#page tbody tr').forEach(row=>{
    row.ondragstart=e=>{from=+row.dataset.index;e.dataTransfer.setData('text/plain',String(from));};
    row.ondragover=e=>{e.preventDefault(); row.classList.add('over');};
    row.ondragleave=()=>row.classList.remove('over');
    row.ondrop=e=>{
      e.preventDefault(); row.classList.remove('over');
      if(from!=null) reorder(from,+row.dataset.index).catch(err=>notify(err.message));
      from=null;
    };
    row.ondragend=()=>{from=null;};
  });
}
function reorder(from,to){
  const ids=state.rules.map(r=>r.id);
  ids.splice(to,0,ids.splice(from,1)[0]);
  return change('rules/order','PUT',{ids});
}
function show(title,body,handle=null,button='保存',wide=false){
  save=handle;
  $('dialog h2').textContent=title;
  $('#fields').innerHTML=body;
  $('#error').textContent='';
  $('#submit').hidden=!save;
  $('#submit').textContent=button;
  dialog.classList.toggle('wide',wide);
  if(!dialog.open) dialog.showModal();
}
const field=(name,label,value='',type='text',needed=true)=>`<label>${label}<input name="${name}" type="${type}" value="${esc(value)}" ${needed?'required':''} ${type==='password'?'autocomplete="new-password"':''}></label>`;
function edit(k,id){
  const v=id?byId(k,id):{};
  const path=k+(id?'/'+id:'');
  const send=data=>change(path,id?'PUT':'POST',data);
  const title=labels[k]+(id?'を編集':'を追加');
  if(k==='accounts'||k==='trash'){
    const restore=k==='trash', optional=id&&!restore;
    show(restore?'メールデータを復元':title,
      field('email','ログインアドレス',v.email,'email')+field('password','新しいパスワード（12〜256バイト）','','password',!optional)+
      (optional?'<p>パスワードを変更しない場合は空欄にします。</p>':restore?'<p>使用中のアドレスには復元できません。配送ルールは別途設定してください。</p>':''),
      f=>{
        const data=Object.fromEntries(f);
        if(!data.password) delete data.password;
        return restore?change(path+'/restore','POST',data):send(data);
      },restore?'復元':'保存');
  }else if(k==='domains'){
    const fields={selector:'DKIM セレクター（既定は default）',dkim:'DKIM 公開鍵 TXT',spf:'SPF TXT',dmarc:'DMARC TXT',sts_id:'MTA-STS ID',tlsrpt:'TLS-RPT TXT'};
    if(v.dkim_managed) { delete fields.selector; delete fields.dkim; }
    const dnsField=([n,l])=>n==='dkim'
      ? `<label>${l}（引用符付きの複数行も可）<textarea name="dkim" rows="4">${esc(v.dns?.dkim)}</textarea></label>`
      : field(n,l,v.dns?.[n],'text',false);
    show(title,field('name','受信ドメイン名',v.name)+`<p>MX は ${esc(state.server.hostname)}、IP は ${esc(state.server.ips.join(' / '))} を使用します。</p><details><summary>DNS 検査の期待値を変更（任意）</summary><p>空欄には既定値が適用されます。登録後に DNS を確認し、DNS 事業者側で設定してください。</p>${Object.entries(fields).map(dnsField).join('')}</details>`,
      f=>{const {name,...dns}=Object.fromEntries(f);return send({name,dns});});
  }else{
    if(!state.accounts.length||!state.domains.length) return notify('先にドメインとアカウントを登録してください');
    show(title,`<label>受信ドメイン<select name="domain_id">${state.domains.map(d=>`<option value="${d.id}" ${d.id===v.domain_id?'selected':''}>${esc(d.name)}</option>`).join('')}</select></label>
      <label>一致方法<select name="kind"><option value="exact">完全一致</option><option value="regex" ${v.kind==='regex'?'selected':''}>正規表現</option></select></label>`+
      field('pattern','受信アドレス / パターン',v.pattern)+
      `<p>小文字のアドレス全体に照合します。正規表現の例　<code>sales[0-9]+@.*</code></p><fieldset><legend>配送先（複数選択可）</legend>${state.accounts.map(a=>`<label><input type="checkbox" name="targets" value="${a.id}" ${v.targets?.includes(a.id)?'checked':''}>${esc(a.email)}</label>`).join('')}</fieldset>`,
      f=>send({...Object.fromEntries(f),targets:f.getAll('targets')}));
  }
}
function dkimPanel(id){
  const d=byId('domains',id);
  const rec=d.dkim_record;
  if(!rec){
    const suggestion=d.dns.selector||'mc'+new Date().toISOString().slice(0,7).replace('-','');
    show('DKIM 鍵の作成',
      `<p>${esc(d.name)} 用の RSA 2048 ビット鍵ペアを作成します。DNS で未使用のセレクターを指定してください。</p>`+
      field('selector','セレクター',suggestion)+
      `<small id="keyName"></small><p>公開鍵は DNS 検査の期待値に保存されます。秘密鍵はサーバーに保管します。DNS への登録と署名ソフトの設定は別途必要です。</p>`,
      async form=>{
        await change('domains/'+id+'/dkim','POST',{selector:form.get('selector').trim()});
        if(token && byId('domains',id)?.dkim_record) dkimPanel(id);
      },'鍵ペアを作成');
    const input=$('#fields [name=selector]');
    input.maxLength=63;
    input.oninput=()=>$('#keyName').textContent=input.value.toLowerCase()+'._domainkey.'+d.name;
    input.oninput();
    return;
  }
  show('DKIM 公開鍵 · '+d.name,
    `<div class="tools">${tag(d.dkim_managed?'Mycarrier で作成':'外部の公開鍵')}<strong>TXT</strong>
      <code>${esc(rec.name)}</code>${btn('copy-key','名前をコピー','name')}</div>
    <p>すべての行を1件の TXT レコードとして登録してください。分割した部分は空白を入れずに連結されます。</p>
    <div class="tools">${btn('copy-key','分割してコピー','multiline','primary')}${btn('copy-key','1行でコピー','txt')}
      <small>全文 ${d.dns.dkim.length} 文字 · ${rec.parts.length} 行</small>
    </div>
    <div id="copyResult" role="status"></div>
    <div class="keyParts">${rec.parts.map((part,i)=>`<div>
      <div class="row"><small>${i+1} 行目 · ${part.length} 文字</small>${btn('copy-key','この行をコピー',i)}</div>
      <code>${esc(rec.multiline.split('\n')[i])}</code></div>`).join('')}</div>
    <p>「分割してコピー」は引用符と改行を含みます。「1行でコピー」と各行のコピーは引用符を含みません。</p>
    <div class="tools">${btn('dns','DNS を確認',id)}${d.dkim_managed?btn('remove-key','鍵ペアを削除',id,'danger'):btn('edit-domain','外部の鍵を編集',id)}</div>`,
    null,'',true);
  $('#copyResult').dataset.domain=id;
}
async function copyKey(key){
  const result=$('#copyResult');
  const {dns,dkim_record:rec}=byId('domains',result.dataset.domain);
  const value=key==='txt'?dns.dkim:key==='name'?rec.name:key==='multiline'?rec.multiline:rec.parts[Number(key)];
  const message=key==='multiline'?'引用符付きの全行':key==='txt'?'公開鍵の全文':key==='name'?'レコード名':(Number(key)+1)+' 行目';
  try{
    await navigator.clipboard.writeText(value);
  }catch{
    const box=document.createElement('textarea');
    box.readOnly=true;
    box.value=value;
    result.textContent='選択したテキストを手動でコピーしてください。';
    result.append(box);
    box.select();
    if(!document.execCommand('copy')) return;
  }
  result.textContent=message+'をコピーしました';
}
const statuses={ok:'一致',optional:'設定不要',missing:'未登録',mismatch:'不一致',error:'照会失敗',unverified:'鍵の照合待ち'};
async function dns(id){
  const d=byId('domains',id);
  show(d.name+' の DNS','照会中…',null,'',true);
  const rows=await api('domains/'+id+'/dns');
  if(!dialog.open||!$('dialog h2').textContent.startsWith(d.name+' ')) return;
  $('#fields').innerHTML=table(['種類 / 名前','期待値','現在値','判定'],rows.map(r=>[
    esc(r.label)+'<br><small>'+esc(r.name)+' · '+r.type+'</small>',esc(r.expected.join(' / ')||'—'),esc(r.actual?.join(' / ')||'—'),
    tag(statuses[r.status],r.status==='ok'?'good':r.status==='optional'?'':'bad')]))+
    `<p>Thunderbird 用の CNAME を登録し、Autoconfig を有効にすると <a href="https://autoconfig.${esc(d.name)}/mail/config-v1.1.xml" target="_blank" rel="noreferrer">設定 XML</a> を取得できます。受信は IMAP 993、送信は SMTP 587 です。別名で受信する場合はユーザー名にログイン用メールアドレスを指定してください。</p>`+
    '<p>TXT は期待値と比較します。MTA-STS は別途 HTTPS ポリシーの公開が必要です。</p>'+btn('dkim','DKIM 鍵',id);
}
async function browse(id,offset=0){
  const data=await api('trash/'+id+'/messages/'+offset);
  show('メールの閲覧',`<p>${data.total} 件 · メール原文の先頭を表示します。</p>`+
    data.messages.map(m=>`<details><summary>${esc(m.folder)} · ${esc(m.name)} · ${m.size} B</summary><pre>${esc(m.preview)}</pre></details>`).join('')+
    btn('prev','前へ',id,'',!offset)+btn('next','次へ',id,'',offset+20>=data.total),null,'',true);
  $('#fields').dataset.offset=offset;
}
async function change(path,method,data){
  if(pending) return;
  pending=true; $('#submit').disabled=true;
  try{
    await api(path,method,data);
    dialog.close();
    await refresh();
    notify(path==='apply'?'再読み込みが完了しました':'変更を保存しました');
  }finally{pending=false;$('#submit').disabled=false;}
}
function report(e) {
  if(dialog.open) $('#error').textContent=e.message;
  else notify(e.message);
}
$('#editor').onsubmit=e=>{
  e.preventDefault();
  if(save) save(new FormData(e.target)).catch(report);
};
document.addEventListener('click',async e=>{
  const button=e.target.closest('[data-op]');
  if(!button||pending) return;
  const {op,id}=button.dataset;
  try {
    switch(op){
      case 'logout':return logout();
      case 'refresh':return await refresh();
      case 'close':return dialog.close();
      case 'go':location.hash=id;break;
      case 'new':return edit(id);
      case 'edit':return edit(page,id);
      case 'restore':return edit('trash',id);
      case 'dkim':return dkimPanel(id);
      case 'copy-key':return await copyKey(id);
      case 'edit-domain':return edit('domains',id);
      case 'remove-key':return show('DKIM 鍵ペアを削除',
        `<p>${esc(byId('domains',id).dkim_record.name)} の秘密鍵と公開鍵の期待値を削除します。この操作は取り消せません。DNS と署名ソフト側の設定は残ります。</p>`,
        ()=>change('domains/'+id+'/dkim','DELETE'),'削除する');
      case 'dns':return await dns(id);
      case 'browse':return await browse(id);
      case 'prev':case 'next':return await browse(id,+$('#fields').dataset.offset+(op==='next'?20:-20));
      case 'up':case 'down':return await reorder(+id,+id+(op==='up'?-1:1));
      case 'tls-request':return requestTls(id);
      case 'tls-confirm':return await tlsAction('confirm',{job:id});
      case 'tls-cancel':return await tlsAction('cancel',{job:id});
      case 'apply':return await change('apply','POST');
      case 'delete':{
        const k=page,v=byId(k,id);
        show(labels[k]+'を削除',`<p>${esc(v.name||v.email||v.pattern)} を削除しますか？</p>`+
          (v.dkim_managed?'<p class="danger">このドメインの DKIM 秘密鍵も削除され、復元できません。</p>':'')+
          (k==='accounts'?'<p>設定とパスワードは削除され、メールは7日間ゴミ箱に残ります。処理中は Dovecot を一時停止するため全員の IMAP 接続が切断されます。</p>':''),
          ()=>change(k+'/'+id,'DELETE'), '削除する');
      }
    }
  }catch(err){report(err);}
});
