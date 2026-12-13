'use strict';
const $ = id => document.getElementById(id);
const node = (tag,text='',cls='') => {
  const n=document.createElement(tag); n.textContent=text; n.className=cls; return n;
};
const time=(t,short=false)=>new Date(t*1000).toTimeString().slice(0,short?5:8);
function size(n){
  if(n==null)return '—';
  let unit=0;
  while(n>=1024 && unit<4){n/=1024; unit++}
  return Number(n.toFixed(1))+' '+['B','KiB','MiB','GiB','TiB'][unit];
}
let minutes=15,data,timer,request,admin=false,busy=false;
let candidate=document.body.dataset.session==='1';
const form=$('new-check');
const label={ok:'正常',warn:'待确认',bad:'异常',missing:'缺测'};
function states(samples,i){
  let bad=false,streak=0,last=0;
  return samples.map(s=>{
    if(s.ms[i]===-1){streak=0;bad=false;return 'missing'}
    if(s.t-last>45){bad=false;streak=0}
    last=s.t;
    const failed=s.ms[i]==null;
    streak=failed?Math.max(streak+1,1):Math.min(streak-1,-1);
    if(streak>=2)bad=true;
    if(streak<=-2)bad=false;
    return bad?'bad':failed?'warn':'ok';
  });
}
function sustained(samples,key){
  let end=samples.at(-1)?.t;
  for(let i=samples.length-1;i>=0;i--){
    const x=samples[i];
    if(!x.host || (i+1<samples.length&&samples[i+1].t-x.t>30) || !key(x.host))break;
    if(end-x.t>=300)return true;
  }
  return false;
}
function render(){
  if(!data)return;
  const {host:h,now,names,samples,last}=data;
  const problems=[],events=[];
  let serious=false;
  if(admin){
  const stats=node('div','','resources');
  const cpu=sustained(samples,v=>v.cpu>=90),mem=sustained(samples,v=>v.available<=v.mem*.1);
  function meter(name,value,info,hot){
    const box=node('div','','stat'+(hot?' hot':''));
    const bar=node('progress');bar.max=100;bar.value=value??0;bar.setAttribute('aria-label',name);
    box.append(node('strong',name),node('div',value==null?'—':Number(value.toFixed(1))+'%','value'),bar,node('span',info,'muted'));
    stats.append(box);
  }
  if(!h)problems.push('主机数据缺失'+(last?'，最后采样 '+time(last):''));
  if(h && cpu)problems.push('CPU 使用率持续 5 分钟达到 90%');
  if(h && mem)problems.push('可用内存持续 5 分钟不足 10%');
  const disk=h?100*(1-h.free/h.disk):null;
  if(disk>=85){problems.push('根分区可用 '+size(h.free));serious=disk>=95}
  meter('CPU',h?.cpu,h?h.cores+' 核 · 1 分钟负载 '+h.load:'等待采样',cpu);
  meter('内存',h?100*(1-h.available/h.mem):null,h?'可用 '+size(h.available)+' / '+size(h.mem):'等待采样',mem);
  meter('根分区',disk,h?'可用 '+size(h.free)+' / '+size(h.disk):'等待采样',disk>=85);
  const net=node('div','','net');
  net.append(node('span','↓ 接收 '+size(h?.rx)+'/s'),node('span','↑ 发送 '+size(h?.tx)+'/s'));
  if(h)net.append(node('span','已运行 '+Math.floor(h.uptime/86400)+' 天 '+Math.floor(h.uptime/3600)%24+' 小时','muted'));
  $('stats').replaceChildren(stats,net);
  renderManagement();
  }
  const start=now-minutes*60;
  const scale=node('div','','service scale'),axis=node('div','','line');
  axis.append(node('span',time(start,true)),node('span',time(now,true)));
  scale.append(node('span','检查项'),node('span','当前'),axis);
  if(admin)scale.append(node('span','耗时'));
  $('services').replaceChildren(...(names.length?[scale]:[]));
  names.forEach((name,i)=>{
    const state=states(samples,i);
    const latest=samples.at(-1);
    const current=!latest||now-latest.t>45?'missing':state.at(-1);
    if(current!=='ok')problems.push(name+' '+label[current]);
    if(current==='bad')serious=true;
    state.forEach((v,k)=>{
      if(v==='bad' && state[k-1]!=='bad')events.push([samples[k].t,name+' 连续两次检查失败','bad']);
      if(v==='ok' && state[k-1]==='bad')events.push([samples[k].t,name+' 已恢复','ok']);
    });
    const row=node('div','','service'),line=node('div','','line');
    const step=minutes*2;
    for(let j=0;j<30;j++){
      const t=start+step*j;
      const values=state.filter((_,k)=>samples[k].t>t && samples[k].t<=t+step);
      const v=values.includes('bad')?'bad':values.includes('warn')?'warn':values.includes('missing')||values.length<step/15?'missing':'ok';
      const tick=node('span','','tick '+v);
      tick.title=time(t)+' – '+time(t+step)+' '+label[v];
      line.append(tick);
    }
    const ms=current==='missing'?null:latest.ms[i];
    row.append(node('strong',name),node('span','● '+label[current],current),line);
    if(admin)row.append(node('span',ms==null?'—':ms+' ms'));
    $('services').append(row);
  });
  if(admin){
  $('events').replaceChildren();
  if(!events.length)$('events').append(node('div','暂无服务状态变化','event muted'));
  for(const [t,msg,cls] of events.sort((a,b)=>b[0]-a[0]).slice(0,20)){
    const row=node('div','','event');row.append(node('time',time(t)),node('span',msg,cls));$('events').append(row);
  }
  }
  $('notice').className=serious?'bad':problems.length?'warn':'';
  $('notice').textContent=problems.join(' · ')||(names.length?'全部 '+names.length+' 项服务正常'+(admin?'，主机资源充足':''):'暂无监控服务');
  $('updated').textContent='更新于 '+time(now)+' · 每 15 秒刷新';
  $('dashboard').hidden=false;
}

function mode(active){
  admin=active;
  $('title').textContent=active?'服务器监控':'服务状态';
  $('dashboard').classList.toggle('admin',active);
  for(const id of ['account','logout','stats','history','manage'])$(id).hidden=!active;
  $('login').hidden=active;
  if(!active){
    for(const id of ['stats','events','checks','result','grant','token-result'])$(id).replaceChildren();
    form.reset();updateKind();hideKey();
  }
}
function access(message){
  $('access').hidden=false;$('access').textContent=message;
}
function clear(){
  data=null;$('dashboard').hidden=true;$('updated').textContent='';
  $('services').replaceChildren();$('notice').textContent='';mode(false);
}
function stop(){
  clearTimeout(timer);request?.abort();request=null;clear();
}
async function refresh(){
  if(document.hidden||request)return;
  clearTimeout(timer);
  const c=request=new AbortController();$('refresh').disabled=true;
  const limit=setTimeout(()=>c.abort(),9000);
  const get=path=>fetch(path,{cache:'no-store',signal:c.signal});
  try{
    let r;
    if(candidate){
      r=await get('/api/admin');
      if(c!==request)return;
      if(!r.ok){
        clear();
        if([401,403].includes(r.status))candidate=false;
        access(r.status===403?'Permission denied · 仅显示公开状态':r.status===401?'登录已过期，当前显示公开状态':'管理数据暂不可用，当前显示公开状态');
      }
    }
    const full=Boolean(r?.ok);
    if(!full)r=await get('/api/status');
    if(!r.ok)throw Error();
    const result=await r.json();
    if(c!==request)return;
    if(!full)for(const sample of result.samples)sample.ms=sample.up;
    if(full)$('access').hidden=true;
    mode(full);data=result;render();
  }catch{
    if(c===request){clear();$('notice').className='bad';$('notice').textContent='暂时无法获取数据，15 秒后重试'}
  }finally{
    clearTimeout(limit);
    if(c===request){request=null;$('refresh').disabled=false;timer=setTimeout(refresh,15000)}
  }
}
function updateKind(){
  const kind=form.elements.kind.value;
  const field=form.elements.target;
  $('target-label').hidden=field.disabled=kind==='database';
  $('target-caption').textContent=kind==='tcp'?'主机和端口':'检查地址';
  field.placeholder=kind==='tcp'?'example.org:443':'https://example.org/health';
}
function hideKey(){$('secret').hidden=true;$('key').value=''}
function renderManagement(){
  $('count').textContent=data.checks.length+' / 32';
  $('checks').replaceChildren();
  for(const check of data.checks){
    const row=node('div','','row'),description=node('div');
    description.append(node('strong',check.name),node('div',check.url||check.address||'IAM 数据库 · SELECT 1','muted'));
    const remove=node('button','删除');
    remove.setAttribute('aria-label','删除 '+check.name);
    remove.onclick=()=>{
      if(confirm('停止监控「'+check.name+'」？这不会关闭实际服务。'))mutate('/api/checks/'+check.id,'DELETE');
    };
    row.append(description,remove);$('checks').append(row);
  }
  $('issue').textContent=data.tokenUntil?'重新生成令牌':'生成令牌';
  $('revoke').hidden=!data.tokenUntil;
  $('grant').textContent=data.tokenUntil?'到期时间 '+new Date(data.tokenUntil*1000).toLocaleString():'尚未启用';
  if(!data.tokenUntil)hideKey();
}
async function mutate(url,method,payload){
  if(busy||!admin)return;
  busy=true;
  const token=url==='/api/token';
  const out=$(token?'token-result':'result');
  out.textContent='正在保存…';out.className='muted';
  if(token)hideKey();
  clearTimeout(timer);request?.abort();request=null;
  try{
    const r=await fetch(url,{method,headers:{'X-Monitor-Request':'1','Content-Type':'application/json'},body:JSON.stringify(payload),signal:AbortSignal.timeout(10000)});
    if(!admin)return;
    if([401,403].includes(r.status)){candidate=false;clear();access('Permission denied · 仅显示公开状态');return}
    if(!r.ok)throw Error(({409:'名称重复或检查项已达 32 个',404:'服务已被删除',422:'请检查名称和目标地址，仅允许公网目标和预设的内部服务',400:'请求格式无效'})[r.status]||'保存失败，请刷新后重试');
    if(token && method==='POST'){
      const value=await r.json();
      if(!admin)return;
      $('key').value=value.token;$('secret').hidden=false;$('key').select();
    }
    if(payload){form.reset();updateKind()}
    out.className='ok';
    out.textContent=token?(method==='POST'?'已生成新令牌':'令牌已撤销'):(payload?'服务已添加':'已停止监控');
  }catch(e){if(admin){out.className='bad';out.textContent=e.message}}
  finally{busy=false;request?.abort();request=null;refresh()}
}
form.elements.kind.onchange=updateKind;
form.onsubmit=e=>{
  e.preventDefault();
  const kind=form.elements.kind.value,target=form.elements.target.value.trim();
  const payload={kind,name:form.elements.name.value.trim()};
  if(kind==='http')payload.url=target;
  if(kind==='tcp')payload.address=target;
  mutate('/api/checks','POST',payload);
};
$('issue').onclick=()=>{if(!data.tokenUntil||confirm('重新生成会立即撤销原令牌，是否继续？'))mutate('/api/token','POST')};
$('revoke').onclick=()=>{if(confirm('立即撤销自动化令牌？'))mutate('/api/token','DELETE')};
document.querySelectorAll('[data-min]').forEach(b=>b.onclick=()=>{
  minutes=Number(b.dataset.min);
  document.querySelectorAll('[data-min]').forEach(x=>x.setAttribute('aria-pressed',String(x===b)));
  render();
});
$('refresh').onclick=refresh;
document.addEventListener('visibilitychange',()=>document.hidden?stop():refresh());
window.addEventListener('pagehide',stop);
window.addEventListener('pageshow',e=>{if(e.persisted)location.reload()});
if(location.search==='?denied'){access('Permission denied · 仅显示公开状态');history.replaceState(null,'','/')}
refresh();
