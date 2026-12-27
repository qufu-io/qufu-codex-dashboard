import { invoke } from '@tauri-apps/api/core';
import { translate, type Language } from './i18n';
import './style.css';
import {version as appVersion} from '../package.json';

import {mountHistory} from './history';
if(new URLSearchParams(location.search).has('history')) {void mountHistory();} else {
type Usage={cache_missing?:boolean;reasoning_missing?:boolean;input:number;cache:number;write:number;output:number;reasoning:number;total:number};
type Thread={id:string;title:string;workspace:string;group:string;updated:number;tokens:number|null};
type Child={usdApproximate?:boolean;usdPartial?:boolean;id:string;title:string;usage:Usage|null;usd:number|null;status:string;internal:boolean};
type Detail={used?:number|null;rawTotal?:number|null;turn?:{id:string;status:string;usagePartial?:boolean;used:number|null;rawTotal:number|null;durationMs:number|null;effort:string|null}|null;lastCompletedTurn?:{used:number|null;rawTotal:number|null}|null;turnChildUsage?:Usage|null;turnChildUsd?:number|null;usdApproximate?:boolean;usdPartial?:boolean;lastUsdApproximate?:boolean;lastUsdPartial?:boolean;childUsdApproximate?:boolean;childUsdPartial?:boolean;thread:Thread;usage:Usage|null;lastUsage:Usage|null;lastUsd:number|null;context:{used:number;capacity:number;percent:number}|null;contextCapacity:number|null;usd:number|null;tpm:number|null;model:string;status:string;models:{model:string;usage:Usage;usd:number|null;usdApproximate?:boolean;usdPartial?:boolean}[];warnings:string[];children:Child[];childUsage:Usage|null;childUsd:number|null;childrenComplete:boolean};
type QuotaWindow={used_percent:number;window_minutes:number;resets_at:number;token_estimate?:{used:number|null;capacity:number|null;rawCapacity?:number|null;rawUsed?:number|null;rawCapacityBasis?:string|null;apiUsdUsed?:number|null;apiUsdCapacity?:number|null;solEquivalent?:{apiUsdUsed?:number|null;apiUsdCapacity?:number|null;used:number|null;capacity:number|null;intervals:number;observedIntervals:number;reliability:string};localTokens:number|null;approximate:boolean;intervals:number;resets:number;medianErrorPercent:number|null;p90ErrorPercent:number|null;validationCount?:number;reliability?:string;method?:string;localComplete?:boolean}|null};
type Snapshot={sessions:Thread[];detail:Detail|null;quota:{at:number;stale:boolean;source:string;value:{primary?:QuotaWindow;secondary?:QuotaWindow;plan_type?:string|null;account_key?:string|null}}|null;pricing?:{updatedAt:number;origin:string;checking:boolean;missingModels?:number;matchedModels?:number};errors:string[];follow:{id:string|null;reason:string}};
type Settings={weeklyDisplay:'usd'|'tokens';schemaVersion:number;selected:string|null;topmost:boolean;autoFollow:boolean;opacity:number;theme:'dark'|'light';language:Language};
let settings:Settings={weeklyDisplay:'usd',schemaVersion:7,selected:null,topmost:false,autoFollow:true,opacity:0.67,theme:'dark',language:'en'};
let state:Snapshot|null=null,drawer=false,panel:'details'|'settings'|null=null,busy=false,error='',lastList='';
type UpdateInfo={available:boolean;version?:string;currentVersion:string};
let updateInfo:UpdateInfo|null=null,updatePhase:'idle'|'checking'|'installing'|'failed'|'installed'='idle',updateProblem='';
const app=document.querySelector<HTMLDivElement>('#app')!;
const paths:Record<string,string>={settings:'m9 3-.6 2.2-1.9 1.1-2.2-.6-2.4 4.2L3.5 12l-1.6 2.1 2.4 4.2 2.2-.6 1.9 1.1L9 21h6l.6-2.2 1.9-1.1 2.2.6 2.4-4.2-1.6-2.1 1.6-2.1-2.4-4.2-2.2.6-1.9-1.1L15 3H9ZM12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8',more:'m6 9 6 6 6-6',pin:'m8 3 8 0-1 6 3 3H6l3-3-1-6M12 12v9',refresh:'M20 7v5h-5M4 17v-5h5M6 6a8 8 0 0 1 13 3M18 18a8 8 0 0 1-13-3',close:'m6 6 12 12M6 18 18 6'};
const icon=(name:string)=>`<svg viewBox="0 0 24 24" aria-hidden="true"><path d="${paths[name]}"/></svg>`;
const esc=(s:unknown)=>String(s??'').replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]!));
const t=(value:string)=>translate(value,settings.language);
const number=(n:number|null|undefined)=>n==null?'—':Intl.NumberFormat('en-US',{notation:n>=100000?'compact':'standard',maximumFractionDigits:1}).format(n);
const exact=(n:number|null|undefined)=>n==null?t('Veri bulunamadı'):Intl.NumberFormat(settings.language==='tr'?'tr-TR':'en-US').format(n);
const money=(n:number|null|undefined,approximate=false,partial=false)=>n==null?'—':`${approximate||partial?'≈ ':''}${n.toFixed(n<1?4:2)} $`;
const time=(stamp:number)=>new Date(stamp*1000).toLocaleTimeString(settings.language==='tr'?'tr-TR':'en-GB',{hour:'2-digit',minute:'2-digit'});
app.innerHTML=`<header><img id="logo" src="/logo.png" alt="Qufu" width="28" height="28" draggable="false"><span class="divider" aria-hidden="true">|</span><button id="sessionTitle" class="session-title"></button><span id="status" class="status"></span><button id="pin" class="icon">${icon('pin')}</button><button id="settingsToggle" class="icon">${icon('settings')}</button></header><div id="error" role="alert" hidden></div><div id="workspace" class="workspace"></div><main><section id="metrics"></section><section class="limits"><div id="five"></div><div id="week"></div></section><footer><span id="source"></span><button id="refresh" class="text-button">${icon('refresh')}<span></span></button><button id="detailsToggle" class="text-button"><span></span>${icon('more')}</button></footer><section id="panel" hidden></section><div id="releaseFooter"><section class="updates" aria-labelledby="updatesHeading"><div class="updates-heading"><h3 id="updatesHeading">${t('Sürüm')}</h3><span>${esc(appVersion)}</span></div><div class="update-actions"><button id="checkUpdate" class="text-button"></button><button id="openReleases" class="text-button">GitHub</button><span id="updateStatus" role="status" aria-live="polite"></span></div><p id="updateDetails" class="note" hidden></p></section><address class="author"><span>qufu.io</span><span>alper@qufu.io</span></address></div></main><aside id="drawer" hidden><div class="drawer-heading"><strong id="drawerHeading"></strong><button id="closeDrawer" class="icon">${icon('close')}</button></div><div id="sessionList"></div><p id="drawerNote" class="drawer-note"></p></aside>`;
const el=(id:string)=>document.getElementById(id)!;
function label(id:string,value:string){el(id).setAttribute('aria-label',t(value));el(id).title=t(value);}
function countdown(stamp:number){const n=Math.max(0,stamp-Math.floor(Date.now()/1000));if(!n)return t('Yeni limit verisi bekleniyor');const d=Math.floor(n/86400),h=Math.floor(n%86400/3600),m=Math.floor(n%3600/60);return settings.language==='tr'?`${d?d+'g ':''}${h}s ${m}dk`:`${d?d+'d ':''}${h}h ${m}m`;}
function metric(title:string,value:string,help:string,accent=false,partial=false){return `<div class="metric${accent?' accent':''}" title="${esc(help)}"><span>${t(title)}${partial?` <small class="partial-label">${t('Kısmi')}</small>`:''}</span><strong>${value}</strong></div>`;}
function breakdown(u:Usage|null|undefined,className:string){return `<div class="token-breakdown ${className}">${metric('Input',number(u?.input),`${t('Cache dahil girdi')}: ${exact(u?.input)}`)+metric('Output',number(u?.output),`${t('Reasoning dahil çıktı')}: ${exact(u?.output)}`)+metric('Cache',number(u?.cache_missing?null:u?.cache),t('Input içindeki cache; toplamda tekrar eklenmez.'))}</div>`;}
function contextHTML(){const c=state?.detail?.context,valid=c&&Number.isFinite(c.percent)&&c.capacity>0&&c.used>=0&&c.percent>=0&&c.percent<=100;const value=valid?`%${c.percent.toFixed(1)}`:'—',capacity=c?.capacity??state?.detail?.contextCapacity;return `<div id="contextUsage" role="button" tabindex="0" data-history="context" aria-label="${t('Context geçmişi')}" class="history-link ${valid&&c.percent>80?'usage-warning':''}" title="${esc(valid?`${exact(c.used)} / ${exact(c.capacity)} · ${t('Son ölçülen context kullanımı.')}`:t('Veri bulunamadı'))}"><div class="context-heading"><span>${t('Context doluluğu')} <span class="context-amount">(${valid?number(c.used):'—'}/${typeof capacity==='number'&&capacity>0?number(capacity):'—'})</span></span><strong>${value}</strong></div><div class="track context-track" role="progressbar" aria-label="${t('Context doluluğu')}" ${valid?`aria-valuenow="${c.percent}" aria-valuemin="0" aria-valuemax="100"`:''}><span style="width:${valid?c.percent:0}%"></span></div></div>`;}
function subscription(){const q=state?.quota,plan=q?.value.plan_type;if(!plan)return t('Bilinmiyor');const names:Record<string,string>={free:'Free',plus:'Plus',pro:'Pro',prolite:'Pro Lite',promax:'Pro Max',team:'Team',business:'Business',enterprise:'Enterprise',edu:'Edu',go:'Go'};return `${names[plan]??plan}${q?.stale?' · '+t('Son bilinen'):''}`;}
function agentsHTML(d:Detail){return `<span>${t('Subagent’lar')} <small>${d.children.length}</small></span><strong>${number(d.childUsage?.total)} <small>token</small></strong><strong title="${esc(d.childUsdPartial?t('Doğrulanabilen kısmi maliyet'):t('Ana session’dan ayrı'))}">${money(d.childUsd,d.childUsdApproximate,d.childUsdPartial)}</strong>${!d.childrenComplete||d.childUsdPartial?`<small class="partial-label" title="${esc(t('Eksik kayıt var'))}">${t('Kısmi')}</small>`:''}`;}
function quotaHTML(w:QuotaWindow|undefined,title:string){
 const valid=w&&Number.isFinite(w.used_percent)&&w.used_percent>=0&&w.used_percent<=100,e=w?.token_estimate;
 const usable=e?.reliability!=='unstable'&&e?.reliability!=='insufficient';
 const provisional=!!e&&!['validated','limited'].includes(e.reliability??'');
 const estimated=valid&&usable&&e?.approximate&&e.used!=null&&e.capacity!=null&&Number.isFinite(e.used)&&Number.isFinite(e.capacity)&&e.used>=0&&e.capacity>0;
 const compact=(value:number)=>Intl.NumberFormat('en-US',{notation:'compact',minimumFractionDigits:3,maximumFractionDigits:3}).format(value);
 const rawEstimated=valid&&usable&&e?.approximate&&e.rawUsed!=null&&e.rawCapacity!=null&&Number.isFinite(e.rawUsed)&&Number.isFinite(e.rawCapacity)&&e.rawUsed>=0&&e.rawCapacity>0;
 const sol=w?.window_minutes===10080?e?.solEquivalent:null;
 const solEstimated=valid&&sol?.capacity!=null&&sol.used!=null&&Number.isFinite(sol.capacity)&&Number.isFinite(sol.used);
 const tokenAmount=solEstimated?`≈ ${compact(sol!.used!)} / ${compact(sol!.capacity!)} Token`:rawEstimated?`≈ ${compact(e!.rawUsed!)} / ${compact(e!.rawCapacity!)} Token`:estimated?`≈ ${compact(e.used!)} / ${compact(e.capacity!)} ${t('N eşdeğeri')}`:e?.localTokens!=null?`${compact(e.localTokens)} / — Token`:'(—/— Token)';
 const weekly=w?.window_minutes===10080;
 const api=weekly?sol:e;
 const dollars=settings.weeklyDisplay==='usd'&&weekly;
 const priced=valid&&api?.reliability!=='insufficient'&&(weekly||api?.reliability!=='unstable')&&api?.apiUsdUsed!=null&&api.apiUsdCapacity!=null&&Number.isFinite(api.apiUsdUsed)&&Number.isFinite(api.apiUsdCapacity)&&api.apiUsdUsed>=0&&api.apiUsdCapacity>0;
 const lowConfidence=dollars&&priced&&api?.reliability==='unstable';
 const amount=dollars?(priced?`≈ ${api!.apiUsdUsed!.toFixed(2)}$ / ${api!.apiUsdCapacity!.toFixed(2)}$`:'— $ / — $'):tokenAmount;
 const measured=e?.localTokens!=null?`${t('Kayıtlı yerel tüketim')}: ${exact(e.localTokens)}. `:'';
 const errors=e?.medianErrorPercent!=null&&e.p90ErrorPercent!=null?`${t('Tipik sapma')}: %${e.medianErrorPercent.toFixed(1)}; ${t('Yüzde 90 hata sınırı')}: %${e.p90ErrorPercent.toFixed(1)}. `:'';
 const reference=estimated?`${t('Referans kapasite')}: ${exact(e.capacity)} ${t('Cache dışı input eşdeğeri')}. `:'';
 const mixNotice=rawEstimated?t('Ham kapasite mevcut gözlenen N/C/O dağılımına göre değişir; resmi sabit kota değildir.')+' ':'';
 const solNotice=sol?`${t('Auto Review için GPT-5.4 fiyatı varsayılır; resmi kota değildir.')} ${t('Gözlemler')}: ${sol.intervals}/${sol.observedIntervals}. ${lowConfidence?t('Dolar tahmini düşük güvenilirlikte.')+' ':''}`:'';
 const help=`${t('API dolar karşılığı gözlenen dağılım ve sabit kısa-context fiyatlarından türetilen tahmindir; abonelik faturası değildir.')} ${solNotice}${t('K = bin; M = milyon; B = milyar token.')} ${estimated||rawEstimated?t('Tahmini pay = resmi yüzde × tahmini kapasite; ölçülen hesap tüketimi değildir.')+' ':''}${reference}${mixNotice}${!state?.quota?.value.account_key?t('Hesap kimliği doğrulanamazsa hesaplar arası kalibrasyon yapılmaz.')+' ':''}${t('Cache dışı input eşdeğeri; resmi token kotası değildir. Her pencere kendi limit gözlemlerinden bağımsız öğrenir.')} ${measured}${e?.localComplete===false?t('Yerel kayıtlar eksik; yerel tüketim doğrulanabilen alt toplamdır.')+' ':''}${e?`${t('Gözlemler')}: ${e.intervals} / ${e.resets}. ${t('Doğrulama örnekleri')}: ${e.validationCount??0}. ${errors}${t(e.reliability==='validated'?'Ayrılmış pencerelerde doğrulandı':e.reliability==='limited'?'Sınırlı doğruluk; ayrılmış pencerelerde ölçüldü':e.reliability==='unstable'?'Tutarsız gözlemler; kapasite gösterilmiyor':'Kalibrasyon öğreniliyor; yeterli bağımsız doğrulama yok.')}`:t('Güvenilir kalibrasyon için yeterli yerel veri yok.')}`;
 const confidence=lowConfidence?t('Düşük güven'):(solEstimated?sol?.reliability==='learning':provisional&&usable&&(rawEstimated||estimated))?t('learning'):'';
 return `<div class="limit-top${valid&&w.used_percent>90?' usage-warning':''}"><span>${t(title)}</span><strong>${valid?'%'+w.used_percent.toFixed(0):'—'}</strong><span class="quota-amount" title="${esc(help)}"><span class="quota-value">${amount}</span>${weekly?`<button id="weeklyDisplay" class="quota-switch" aria-label="${t('Haftalık gösterimi değiştir')}" title="${t('Haftalık gösterimi değiştir')}" aria-pressed="${dollars}">${dollars?'Token':'API $'}</button>`:''}${confidence?`<small class="quota-confidence">${confidence}</small>`:''}</span><span class="reset">${valid?esc(countdown(w.resets_at)):t('Veri yok')}</span></div><div class="track" role="progressbar" aria-label="${t(title)}" ${valid?`aria-valuenow="${w.used_percent}" aria-valuemin="0" aria-valuemax="100"`:''}><span style="width:${valid?w.used_percent:0}%" class="${state?.quota?.stale?'stale ':''}${valid&&w.used_percent>90?'danger':''}"></span></div>`;
}
const quotaMarkup:Record<string,string>={};
function renderLimits(){
 el('five').hidden=['pro','prolite','promax'].includes(state?.quota?.value.plan_type??'');
 const windows=[state?.quota?.value.primary,state?.quota?.value.secondary];
 for(const id of ['five','week']){
  const node=el(id),name=t(id==='five'?'5 saatlik kapasite geçmişi':'Haftalık kapasite geçmişi');
  node.dataset.history=id;node.classList.add('history-link');node.setAttribute('role','group');node.setAttribute('aria-label',name);
  const markup=quotaHTML(windows.find(w=>w?.window_minutes===(id==='five'?300:10080)),id==='five'?'5 saatlik hesap limiti':'Haftalık hesap limiti');
  if(quotaMarkup[id]!==markup){node.innerHTML=markup;quotaMarkup[id]=markup;const link=node.querySelector<HTMLElement>('.limit-top>span:first-child')!;link.dataset.history=id;link.setAttribute('role','button');link.tabIndex=0;link.setAttribute('aria-label',name);}
 }
}
function renderSource(){
 const q=state?.quota,age=q?Math.max(0,Date.now()/1000-q.at):0,stale=!!q&&(q.stale||age>90),live=!!q&&!stale;
 const ago=age<60?t('Az önce'):settings.language==='tr'?`${Math.floor(age/60)} dk önce`:`${Math.floor(age/60)} min ago`;
 el('source').textContent=q?`${stale?`${t('Limitler güncel olmayabilir')} · ${ago}`:`${t('Son güncelleme')}: ${time(q.at)}`}`:t('Hesap limit verisi bekleniyor');
 el('source').classList.toggle('live',live);el('source').title=el('source').textContent??'';
}
function renderList(){const sessions=state?.sessions??[];const key=JSON.stringify([sessions,settings.selected,settings.language]);if(key===lastList)return;lastList=key;el('sessionList').innerHTML=[...sessions].sort((a,b)=>a.group.localeCompare(b.group)||b.updated-a.updated).map(s=>`<button class="session-row ${settings.selected===s.id?'selected':''}" data-id="${esc(s.id)}" title="${esc(s.workspace)}"><span>${esc(s.group)} - ${esc(s.title)}</span></button>`).join('')||`<p class="empty">${t('Session bulunamadı.')}</p>`;}
function priceStatus(){const p=state?.pricing;if(!p)return t('Başlangıç fiyatları');return `${p.checking?t('Güncelleniyor…'):t(p.missingModels?'Kısmi fiyatlar':p.origin==='live'?'Güncel':p.origin==='cache'?'Son kaydedilen fiyatlar':'Başlangıç fiyatları')} · ${new Date(p.updatedAt*1000).toLocaleDateString(settings.language==='tr'?'tr-TR':'en-GB')}`;}
function renderUpdate(){
 el('updatesHeading').textContent=t('Sürüm');
 const busy=updatePhase==='checking'||updatePhase==='installing',button=el('checkUpdate') as HTMLButtonElement;
 button.disabled=busy;el('openReleases').setAttribute('aria-disabled',String(updatePhase==='installing'));
 button.textContent=t(updatePhase==='checking'?'Kontrol ediliyor…':updatePhase==='installing'?'İndiriliyor ve kuruluyor…':updateInfo?.available?'İndir ve kur':'Güncellemeleri kontrol et');
 const message=updatePhase==='checking'?t('GitHub sürümleri kontrol ediliyor.'):updatePhase==='installing'?t('İmza doğrulanacak; kurulum sırasında uygulama yeniden başlayabilir.'):updatePhase==='failed'?t(updateProblem):updatePhase==='installed'?t('Güncelleme kuruldu. Uygulamayı yeniden açabilirsin.'):updateInfo?.available?`${t('Yeni sürüm')}: ${updateInfo.version}`:updateInfo?t('En güncel sürümü kullanıyorsun.'):t('GitHub hesabı gerektirmez. Yalnızca yayınlanmış sürümler kontrol edilir.');
 const short=updatePhase==='checking'?'Kontrol ediliyor…':updatePhase==='installing'?'Kuruluyor…':updatePhase==='failed'?'Başarısız':updatePhase==='installed'?'Kuruldu':updateInfo?.available?`${t('Yeni sürüm')}: ${updateInfo.version}`:updateInfo?'Güncel':'';
 el('updateStatus').textContent=t(short);el('updateStatus').title=message;
 const details=el('updateDetails');details.textContent=['failed','installing','installed'].includes(updatePhase)?message:'';details.hidden=!details.textContent;
}
async function updateAction(){
 if(updatePhase==='checking'||updatePhase==='installing')return;
 const installing=!!updateInfo?.available;updatePhase=installing?'installing':'checking';updateProblem='';renderUpdate();
 try{if(installing){await invoke('install_update');updateInfo=null;updatePhase='installed';}else{updateInfo=await invoke<UpdateInfo>('check_update');updatePhase='idle';}}
 catch{updateProblem=installing?'Güncelleme kurulamadı. GitHub üzerinden indirebilir veya tekrar kontrol edebilirsin.':'Güncelleme kontrol edilemedi. İnternet bağlantısını ve GitHub sürüm sayfasını kontrol et.';updatePhase='failed';updateInfo=null;}
 renderUpdate();void resize().catch(failure);
}
function renderPanel(){
 const target=el('panel');target.hidden=!panel;if(!panel)return;
 if(panel==='settings'){
  const key=`settings-${settings.language}`;
  if(target.dataset.kind!==key){target.dataset.kind=key;target.innerHTML=`<div class="panel-title"><h2>${t('Ayarlar')}</h2><button class="text-button" id="closePanel">${t('Kapat')}</button></div><div class="settings-grid"><div class="settings-toggles"><label><input type="checkbox" id="topmost" ${settings.topmost?'checked':''}>${t('Her zaman üstte')}</label><label><input type="checkbox" id="autoFollow" ${settings.autoFollow?'checked':''}>Auto Follow</label></div><label>${t('Dil')}<select id="language"><option value="tr">Türkçe</option><option value="en">English</option></select></label><label>${t('Tema')}<select id="theme"><option value="dark">${t('Koyu')}</option><option value="light">${t('Açık')}</option></select></label><label>${t('Şeffaflık')} <output id="transparencyValue"></output><input id="transparency" type="range" min="0" max="85" value="${Math.round((1-settings.opacity)*100)}" aria-label="${t('Şeffaflık')}"></label></div><p class="note">${t('API fiyatları')}: <span id="priceStatus"></span></p><p class="note">${t('USD, API eşdeğeri tahmindir; abonelik faturası değildir.')}</p>`;(el('theme') as HTMLSelectElement).value=settings.theme;(el('language') as HTMLSelectElement).value=settings.language;}
  renderUpdate();(el('topmost') as HTMLInputElement).checked=settings.topmost;el('priceStatus').textContent=priceStatus();el('transparencyValue').textContent=`%${Math.round((1-settings.opacity)*100)}`;return;
 }
 target.dataset.kind='details';const d=state?.detail;
 target.innerHTML=`<div class="panel-title"><h2>${t('Session ayrıntıları')}</h2><button class="text-button" id="closePanel">${t('Kapat')}</button></div>${d?`<dl class="detail-facts"><div><dt>CLI Used</dt><dd>${exact(d.used)}</dd></div><div><dt>Raw Total</dt><dd>${exact(d.rawTotal??d.usage?.total)}</dd></div><div><dt>${t('Son tamamlanan görev')}</dt><dd>${exact(d.lastCompletedTurn?.used)} Used</dd></div><div><dt>${t('Görev reasoning')}</dt><dd>${exact(d.lastUsage?.reasoning_missing?null:d.lastUsage?.reasoning)} ? ${esc(d.turn?.effort??'—')}</dd></div><div><dt>${t('Kota hesabı')}</dt><dd>${state?.quota?.value.account_key?esc(state.quota.value.account_key.slice(0,12)):t('Doğrulanamadı')}</dd></div><div><dt>${t('Hesap aboneliği')}</dt><dd>${esc(subscription())}</dd></div><div><dt>${t('Context kapasitesi')}</dt><dd>${exact(d.contextCapacity)}</dd></div></dl><p class="note">${esc(d.model||t('Model bilgisi yok'))}</p><table><thead><tr><th>${t('Model')}</th><th>Input</th><th>Cache</th><th>Output</th><th>USD ≈</th></tr></thead><tbody>${d.models.map(m=>`<tr><td>${esc(t(m.model||'Bilinmiyor'))}</td><td>${exact(m.usage.input)}</td><td>${exact(m.usage.cache_missing?null:m.usage.cache)}</td><td>${exact(m.usage.output)}</td><td>${money(m.usd,m.usdApproximate,m.usdPartial)}</td></tr>`).join('')}</tbody></table><p class="note">${t('Cache yazma')}: ${exact(d.usage?.write)} · Reasoning: ${exact(d.usage?.reasoning_missing?null:d.usage?.reasoning)}. ${t('Reasoning, Output içinde; Cache, Input içindedir.')}</p><p class="note">${t('Görevle eşleşen subagent tüketimi')}: ${exact(d.turnChildUsage?.total)} Token · ${money(d.turnChildUsd,true)}. ${t('Ana görev toplamına eklenmez; eksik ilişkiler dışarıda kalır.')}</p><h3>${t('Bağlı subagent’lar')}</h3><div id="agents" class="agents">${agentsHTML(d)}</div>${d.children.length?`<table><thead><tr><th>Agent</th><th>${t('Toplam token')}</th><th>USD ≈</th></tr></thead><tbody>${d.children.map(c=>`<tr><td>${esc(c.internal?t('Guardian incelemesi'):c.title)}</td><td>${exact(c.usage?.total)}</td><td>${money(c.usd,c.usdApproximate,c.usdPartial)}</td></tr>`).join('')}</tbody></table>`:`<p class="note">${t('Bağlı subagent kaydı yok.')}</p>`}${d.warnings.map(w=>`<p class="note warning">${esc(t(w))}</p>`).join('')}`:`<p class="empty">${t('Önce bir session seç.')}</p>`}`;
}
function render(){
 renderUpdate();
 const d=state?.detail,u=d?.usage;document.documentElement.lang=settings.language;document.documentElement.dataset.theme=settings.theme;
 el('error').hidden=!error;el('error').textContent=error;
 el('sessionTitle').textContent=d?`${d.thread.group} - ${d.thread.title}`:t('Session seç');label('sessionTitle','Session listesini aç');el('sessionTitle').setAttribute('aria-expanded',String(drawer));
 el('status').textContent=`${number(d?.tpm==null?null:d.tpm/60)} tok/s`;el('status').title=`${t(d?.status||'Manuel seçim')} · ${t('Son 60 saniyedeki token tüketimi ÷ 60.')}`;el('status').classList.toggle('running',d?.status==='Çalışıyor');el('workspace').textContent=d?`${d.thread.workspace}`:t('İzlemek istediğin workspace ve session’ı seç.');el('workspace').title=d?.thread.workspace??'';
 label('pin','Her zaman üstte');el('pin').setAttribute('aria-pressed',String(settings.topmost));label('settingsToggle','Ayarlar');label('closeDrawer','Session listesini kapat');
 el('refresh').querySelector('span')!.textContent=t('Yenile');el('detailsToggle').querySelector('span')!.textContent=t('Detaylar');el('drawerHeading').textContent=t('Session’lar');el('drawerNote').textContent=t('Yalnızca tüketimi doğrulanan ana sohbetler.');el('drawer').setAttribute('aria-label',t('Workspace ve session seçimi'));
 el('metrics').innerHTML=`${d?`<div class="metrics-session" title="${esc(`${d.thread.group} - ${d.thread.title}`)}">${esc(d.thread.group)} - ${esc(d.thread.title)}</div>`:''}<div class="total-summary"><div class="total-tokens">${metric('Toplam token',number(d?.rawTotal??u?.total),`Input + Output: ${exact(d?.rawTotal??u?.total)}`)}</div><div class="estimated-price">${metric('Tahmini USD',money(d?.usd,d?.usdApproximate,d?.usdPartial),t(d?.usdPartial?'Doğrulanabilen kısmi maliyet':'USD, API eşdeğeri tahmindir; abonelik faturası değildir.'),false,d?.usdPartial)}</div></div>${breakdown(u,'total-breakdown')}<hr class="metrics-divider"><div class="request-summary"><div class="last-request history-link" role="button" tabindex="0" data-history="turns" aria-label="${t('Görev tüketimi')}">${metric('Son istek token',number(d?.turn?.rawTotal??d?.lastUsage?.total),t('Bir kullanıcı görevinin bütün yanıtları; Cache ve Reasoning tekrar eklenmez.'),false,d?.turn?.usagePartial)}</div><div class="last-price">${metric('Son istek USD',money(d?.lastUsd,d?.lastUsdApproximate,d?.lastUsdPartial),t(d?.lastUsdPartial?'Doğrulanabilen kısmi maliyet':'Son isteğin tahmini API maliyeti.'),false,d?.lastUsdPartial)}</div></div>${breakdown(d?.lastUsage,'last-breakdown')}${d?.turn?`<div class="turn-state">${t('Görev durumu')}: ${t(d.turn.status)} · CLI Used ${number(d.turn.used)}</div>`:''}${contextHTML()}`;

 renderLimits();renderSource();el('drawer').hidden=!drawer;renderList();renderPanel();
}
async function persist(){await invoke('save_settings',{settings});}
async function refresh(){if(busy)return;busy=true;try{state=await invoke<Snapshot>('snapshot',{selected:settings.selected});error=state.errors.length?t('Codex verisi okunamadı. Yenile ile tekrar dene.'):'';if(settings.autoFollow&&state.follow.id&&state.sessions.some(s=>s.id===state!.follow.id)){settings.selected=state.follow.id;await persist();}if(settings.selected&&!state.sessions.some(s=>s.id===settings.selected)){settings.selected=null;await persist();}render();}catch{error=t('Codex verisi okunamadı. Yenile ile tekrar dene.');render();}finally{busy=false;}}
let resizing=false,resizeQueued=false;
async function resize(){
 if(resizing){resizeQueued=true;return;}
 resizing=true;
 try{do{
  resizeQueued=false;
  const width=300;
  app.style.width=`${width}px`;
  const height=Math.ceil(app.getBoundingClientRect().height);
  if(window.innerWidth!==width||window.innerHeight!==height)await invoke('window_preferences',{width,height});
 }while(resizeQueued);}finally{resizing=false;}
}
new ResizeObserver(()=>void resize().catch(failure)).observe(app);
window.addEventListener('resize',()=>void resize().catch(failure));
function failure(){error=t('Ayar kaydedilemedi. Tekrar dene.');render();}
async function applySettings(previous:Settings){if(settings.language!==previous.language)await invoke('menu_language',{language:settings.language});const changes:{topmost?:boolean;alpha?:number}={};if(settings.topmost!==previous.topmost){changes.topmost=settings.topmost;changes.alpha=settings.opacity;}if(settings.opacity!==previous.opacity)changes.alpha=settings.opacity;if(Object.keys(changes).length)await invoke('window_preferences',changes);await persist();render();await resize();}
el('sessionTitle').onclick=()=>{drawer=!drawer;render();};el('closeDrawer').onclick=()=>{drawer=false;render();};
el('sessionList').onclick=async e=>{const item=(e.target as HTMLElement).closest<HTMLElement>('[data-id]');if(!item)return;settings.selected=item.dataset.id!;drawer=false;try{await persist();await refresh();}catch{failure();}};
el('settingsToggle').onclick=()=>{panel=panel==='settings'?null:'settings';el('panel').dataset.kind='';render();void resize().catch(failure);};el('detailsToggle').onclick=()=>{panel=panel==='details'?null:'details';render();void resize().catch(failure);};
el('panel').onclick=e=>{const id=(e.target as HTMLElement).id;if(id==='closePanel'){panel=null;render();void resize().catch(failure);}};
el('panel').oninput=e=>{const target=e.target as HTMLInputElement;if(target.id==='transparency')el('transparencyValue').textContent=`%${target.value}`;};
el('panel').onchange=async e=>{const target=e.target as HTMLInputElement;const previous={...settings};switch(target.id){case 'topmost':settings.topmost=target.checked;break;case 'autoFollow':settings.autoFollow=target.checked;break;case 'theme':settings.theme=target.value as Settings['theme'];break;case 'transparency':settings.opacity=1-Number(target.value)/100;break;case 'language':settings.language=target.value as Language;error='';break;}try{await applySettings(previous);}catch{settings=previous;failure();}};
el('pin').onclick=async()=>{const previous={...settings};settings.topmost=!settings.topmost;try{await applySettings(previous);}catch{settings=previous;failure();}};
el('refresh').onclick=()=>void refresh();
el('checkUpdate').onclick=()=>void updateAction();
el('openReleases').onclick=()=>{if(updatePhase!=='installing')void invoke('open_release_page').catch(()=>{updateProblem='GitHub sayfası açılamadı. Daha sonra tekrar dene.';updatePhase='failed';renderUpdate();});};
async function openHistory(target:HTMLElement){try{await invoke('open_history_window',{metric:target.dataset.history,selected:settings.selected,language:settings.language,theme:settings.theme});}catch{error=t('Geçmiş okunamadı. Pencereyi kapatıp tekrar dene.');render();}}
app.addEventListener('click',e=>{if((e.target as HTMLElement).closest('#weeklyDisplay')){settings.weeklyDisplay=settings.weeklyDisplay==='usd'?'tokens':'usd';renderLimits();void persist().catch(failure);return;}const target=(e.target as HTMLElement).closest<HTMLElement>('[data-history]');if(target)void openHistory(target);});
app.addEventListener('keydown',e=>{if(e.key!=='Enter'&&e.key!==' '||(e.target as HTMLElement).closest('#weeklyDisplay'))return;const target=(e.target as HTMLElement).closest<HTMLElement>('[data-history]');if(target){e.preventDefault();void openHistory(target);}});
document.addEventListener('keydown',e=>{if(e.key==='Escape'){drawer=false;panel=null;render();void resize().catch(failure);}});
async function start(){try{const saved=await invoke<Partial<Settings>&{compact?:boolean}>('load_settings');delete saved.compact;settings={...settings,...saved};if(!['usd','tokens'].includes(settings.weeklyDisplay))settings.weeklyDisplay='usd';if((saved.schemaVersion??0)<7){settings.schemaVersion=7;settings.autoFollow=true;if((saved.schemaVersion??0)<4){settings.opacity=0.67;settings.language='en';}await persist();}await invoke('menu_language',{language:settings.language});await invoke('window_preferences',{topmost:settings.topmost,alpha:settings.opacity});}catch{error=t('Ayar kaydedilemedi. Tekrar dene.');}render();await document.fonts.ready;await resize();await refresh();await resize();setInterval(()=>void refresh(),2000);setInterval(()=>{if(state){renderSource();renderLimits();}},1000);}
void start();

}
