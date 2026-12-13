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
let minutes=15,data,timer,request,denied=false;
const label={ok:'正常',warn:'待确认',bad:'异常',missing:'缺测'};
function states(samples,i){
  let bad=false,streak=0,last=0;
  return samples.map(s=>{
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
  const start=now-minutes*60;
  const scale=node('div','','service scale'),axis=node('div','','line');
  axis.append(node('span',time(start,true)),node('span',time(now,true)));
  scale.append(node('span','检查项'),node('span','当前'),axis,node('span','耗时'));
  $('services').replaceChildren(scale);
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
      const v=values.includes('bad')?'bad':values.includes('warn')?'warn':values.length<step/15?'missing':'ok';
      const tick=node('span','','tick '+v);
      tick.title=time(t)+' – '+time(t+step)+' '+label[v];
      line.append(tick);
    }
    const ms=current==='missing'?null:latest.ms[i];
    row.append(node('strong',name),node('span','● '+label[current],current),line,node('span',ms==null?'—':ms+' ms'));
    $('services').append(row);
  });
  $('events').replaceChildren();
  if(!events.length)$('events').append(node('div','暂无服务状态变化','event muted'));
  for(const [t,msg,cls] of events.sort((a,b)=>b[0]-a[0]).slice(0,20)){
    const row=node('div','','event');row.append(node('time',time(t)),node('span',msg,cls));$('events').append(row);
  }
  $('notice').className=serious?'bad':problems.length?'warn':'';
  $('notice').textContent=problems.join(' · ')||'全部 '+names.length+' 项服务正常，主机资源充足';
  $('updated').textContent='更新于 '+time(now)+' · 每 15 秒刷新';
  $('dashboard').hidden=false;
}
function clear(){
  data=null;$('dashboard').hidden=true;$('updated').textContent='';
  for(const id of ['stats','services','events'])$(id).replaceChildren();
  $('notice').textContent='';
}
function stop(){
  clearTimeout(timer);request?.abort();request=null;clear();
}
async function refresh(){
  if(document.hidden||denied||request)return;
  clearTimeout(timer);
  const c=request=new AbortController();$('refresh').disabled=true;
  const limit=setTimeout(()=>c.abort(),8000);
  try{
    const r=await fetch('/api/status',{cache:'no-store',signal:c.signal});
    if(c!==request)return;
    if(r.status===401||r.status===403){
      denied=true;clear();$('notice').className='bad';
      const login=node('a','重新登录');login.href='/login';
      $('notice').append(r.status===403?'Permission denied · ':'会话已过期 · ',login);return;
    }
    if(!r.ok)throw Error();
    const result=await r.json();
    if(c===request){data=result;render()}
  }catch{
    if(c===request){clear();$('notice').className='bad';$('notice').textContent='暂时无法获取数据，15 秒后重试'}
  }finally{
    clearTimeout(limit);
    if(c===request){request=null;$('refresh').disabled=denied;if(!denied)timer=setTimeout(refresh,15000)}
  }
}
document.querySelectorAll('[data-min]').forEach(b=>b.onclick=()=>{
  minutes=Number(b.dataset.min);
  document.querySelectorAll('[data-min]').forEach(x=>x.setAttribute('aria-pressed',String(x===b)));
  render();
});
$('refresh').onclick=refresh;
document.addEventListener('visibilitychange',()=>{if(!denied)document.hidden?stop():refresh()});
window.addEventListener('pagehide',stop);
window.addEventListener('pageshow',e=>{if(e.persisted)location.reload()});
refresh();
