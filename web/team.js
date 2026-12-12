'use strict';
(()=>{
  const dialog=$('modal');
  const date=t=>new Date(t*1000).toLocaleString('ru-RU',{month:'short',day:'numeric',hour:'2-digit',minute:'2-digit'});
  const labels={edit:'Правка',comment:'Комментарий',suggest:'Предложение',conflict:'Параллельная правка',accept:'Принято',reject:'Отклонено',choose:'Выбор в пакет',record:'Запись дубля',montage:'Монтаж',fragment:'Генерация фрагмента',importPart:'Импорт вставки',recognize:'Проверка слов',voice:'Новый образец'};
  labels.compareImport='Из сравнения';
  labels.trashTake='Дубль в корзине';
  labels.restoreTake='Дубль восстановлен';
  const roles={owner:'Владелец',editor:'Редактор',reviewer:'Рецензент'};
  let last='',seen='',pending=false;
  window.requestLogin=(reason='')=>{
    sessionStorage.removeItem('voice-invite');
    if($('inviteKey')){$('loginError').textContent=reason;return}
    token='';
    if(pollTimer)clearInterval(pollTimer);
    document.body.className='locked';
    if(dialog.open)dialog.close();
    const card=document.createElement('main');
    card.id='login';
    card.innerHTML='<form><small>VICTORY · VOICE STUDIO</small><h1>Войти в студию</h1><p>Введи личный код приглашения от владельца студии.</p><input id="inviteKey" aria-label="Код приглашения" type="password" maxlength="64" required autocomplete="off"><button class="primary wide">Войти</button><p class="warn" id="loginError"></p></form>';
    document.body.append(card);$('inviteKey').focus();
    $('loginError').textContent=reason;
    card.querySelector('form').onsubmit=async e=>{
      e.preventDefault();
      const code=$('inviteKey').value.trim();
      if(!/^[a-f0-9]{32}$/.test(code)){$('loginError').textContent='Проверь код приглашения';return}
      token=code;
      try{await api('info');sessionStorage.setItem('voice-invite',code);location.reload()}
      catch(e){token='';$('loginError').textContent=e.message}
    };
  };
  window.teamControls=()=>{
    const me=info.team.me;
    document.body.dataset.role=me.role;
    $('teamBtn').title=me.name+' · '+roles[me.role];
    if(me.role==='reviewer')for(const id of ['actor','text','style','notes'])$(id).readOnly=true;
  };
  const lastText=x=>x?x.author.name+' · '+(labels[x.kind]||x.kind)+' · '+date(x.time):'Пока без правок';
  window.showLastChange=x=>{
    last=seen=x?.id||'';
    $('lastChange').textContent=lastText(x);
    $('lastChange').classList.remove('warn');
  };
  $('reloadLine').onclick=async()=>{if(!row)return;await save();await select(row.id)};
  setInterval(async()=>{
    if(!row||!token||!info?.team.enabled||document.hidden||pending)return;
    const id=row.id;
    pending=true;
    try{
      const latest=await api('changes',{id});
      if(!latest||row.id!==id||latest.id===seen)return;
      seen=latest.id;
      $('lastChange').textContent=lastText(latest);
      $('lastChange').classList.toggle('warn',latest.id!==last);
      $('reloadLine').hidden=false;
    }catch{}finally{pending=false}
  },5000);
  const title=()=>esc(info.team.me.name)+' · '+roles[info.team.me.role];
  const button=(id,label,active)=>'<button data-tab="'+id+'" class="'+(id===active?'active':'')+'">'+label+'</button>';
  function tabs(tab){
    return '<div class="teamTitle"><span>'+title()+'</span>'+(!localKey?'<button id="leave">Выйти</button>':'')+'</div><nav class="tabsTeam">'+button('line','Эта реплика',tab)+button('pending','Предложения',tab)+button('all','Журнал',tab)+(info.team.me.role==='owner'?button('members','Участники',tab):'')+'</nav>'
  }
  function bindTabs(){
    for(const b of dialog.querySelectorAll('[data-tab]'))b.onclick=()=>open(b.dataset.tab);
    if($('leave'))$('leave').onclick=async()=>{await save();sessionStorage.removeItem('voice-invite');location.reload()};
  }
  function membersPanel(data){
    const members=data.members.map(x=>'<div class="personRow"><span>'+esc(x.name)+' · '+roles[x.role]+'</span><button data-revoke="'+x.id+'">Отозвать доступ</button></div>').join('');
    return '<h3>Доступ к студии</h3><p>Открой на другом устройстве <b>http://&lt;IP компьютера&gt;:'+info.team.port+'/</b> и введи личный код. Для внешнего подключения используй защищённую сеть. Встроенный HTTP не шифрует трафик.</p>'+
      '<form id="memberForm"><div class="pair"><input id="memberName" placeholder="Имя участника" aria-label="Имя участника" maxlength="48" required><select id="memberRole" aria-label="Роль"><option value="reviewer">Рецензент</option><option value="editor">Редактор</option></select></div><p class="note">Рецензент слушает, комментирует и предлагает текст. Редактор также меняет реплики, создаёт дубли и принимает предложения. Выпуском пакета управляешь ты.</p><button class="primary wide">Создать приглашение</button></form>'+
      (data.key?'<div class="keyBox">Код виден один раз. Передай его участнику лично.<input readonly aria-label="Личный код" id="newCode" value="'+data.key+'"></div>':'')+
      '<h3>Активные приглашения</h3>'+(members||'<p>Ещё никого не пригласили.</p>');
  }
  async function members(action='list',args={}){
    const data=await api('members',{action,...args});
    if(!dialog.open||modalMode!=='team'||!$('people'))return;
    $('people').innerHTML=membersPanel(data);
    if($('newCode'))$('newCode').onclick=e=>e.target.select();
    $('memberForm').onsubmit=e=>{e.preventDefault();members('invite',{name:$('memberName').value,role:$('memberRole').value})};
    for(const b of dialog.querySelectorAll('[data-revoke]'))b.onclick=()=>{
      if(confirm('Закрыть доступ по этому коду? История участника останется.'))members('revoke',{member:b.dataset.revoke})
    }
  }
  const fields={text:'Текст',actor:'Персонаж',notes:'Заметка',style:'VoxCPM2',zonos_style:'ZONOS3-Mini',star:'Избранное'};
  function changes(x,action){
    if(!x.draft)return '';
    const prev=action?entry.draft:x.previous;
    const choose=action&&x.kind==='conflict';
    const display=v=>typeof v==='boolean'?(v?'Да':'Нет'):(v||'—');
    return Object.entries(fields).filter(([k])=>(x.kind!=='suggest'||k==='text')&&x.draft[k]!==prev?.[k]).map(([k,label])=>
      '<div class="teamDiff"><label>'+(choose?'<input type="checkbox" data-field="'+k+'" '+(x.previous?.[k]===prev?.[k]?'checked':'')+'> ':'')+label+'</label><del>'+esc(display(prev?.[k]))+'</del><ins>'+esc(display(x.draft[k]))+'</ins></div>'
    ).join('');
  }
  function item(y){
    const x=y.event;
    const action=y.pending&&info.team.me.role!=='reviewer'&&y.line===row?.id;
    const related=y.line===row?.id&&entry.takes.find(t=>t.id===x.target||t.series===x.target);
    return '<article class="teamItem"><div class="teamTitle"><b>'+esc(x.author.name)+'</b><small>'+date(x.time)+'</small></div><div class="teamTitle"><span class="'+(y.pending?'warn':'good')+'">'+labels[x.kind]+(y.pending?' · на рассмотрении':'')+'</span><button data-go="'+y.line+'">'+esc(y.wave||y.line)+'</button></div>'+
      (x.note?'<p>'+esc(x.note)+'</p>':'')+
      (related?'<button data-preview="'+related.id+'">К дублю '+(entry.takes.indexOf(related)+1)+'</button>':'')+
      (x.kind==='choose'&&!x.target?'<p>Дубль снят с публикации</p>':'')+
      changes(x,action)+(action?'<div class="pair"><button data-accept="'+x.id+'">'+(x.kind==='conflict'?'Применить отмеченное':'Принять текст')+'</button><button data-reject="'+x.id+'">Отклонить</button></div>':'')+'</article>';
  }
  function form(){
    return '<div class="teamForm"><div class="teamTitle"><b>'+esc(row.wave)+'</b><small>Текущий текст</small></div><p>'+esc(entry.draft.text)+'</p>'+
      '<select id="proposalType" aria-label="Тип сообщения"><option value="comment">Комментарий к реплике</option>'+(take?'<option value="take">Комментарий к дублю '+(entry.takes.indexOf(take)+1)+'</option>':'')+'<option value="suggest">Предложить свой текст</option></select>'+
      '<textarea id="proposedText" rows="3" maxlength="1500" hidden aria-label="Предлагаемый текст"></textarea>'+
      '<textarea rows="2" maxlength="1800" id="reviewNote" placeholder="Что стоит изменить?" aria-label="Комментарий"></textarea><button class="primary" id="sendReview">Оставить комментарий</button></div>';
  }
  let call=0;
  async function open(tab){
    const current=++call;
    if(dirty)await save();
    if(tab==='line'&&!row)tab='all';
    if(tab==='members'){
      modal('team','Команда',tabs(tab)+'<div id="people"></div>');bindTabs();
      if(info.team.enabled)await members();
      else $('people').innerHTML='<p>Студия доступна на этом компьютере. Для приглашения участников заверши работу через настройки и запусти <b>sh start.sh</b>.</p>';
      return;
    }
    const id=row?.id;
    const data=await api('feed',{id:tab==='line'?id:'',pending:tab==='pending'});
    if(call!==current||id!==row?.id)return;
    modal('team','Команда',tabs(tab)+(tab==='line'?form():'')+
      (data.map(item).join('')||'<div class="empty">Здесь пока нет записей</div>'));
    bindTabs();
    if($('sendReview')){
      const targetTake=take?.id;
      $('proposalType').onchange=()=>{
        const suggest=$('proposalType').value==='suggest';
        $('proposedText').hidden=!suggest;
        if(suggest&&!$('proposedText').value)$('proposedText').value=entry.draft.text;
        $('sendReview').textContent=suggest?'Предложить текст':'Оставить комментарий';
      };
      $('sendReview').onclick=async()=>{
        const type=$('proposalType').value;
        const note=$('reviewNote').value.trim();
        $('sendReview').disabled=true;
        try{
          await api('review',{id,kind:type==='take'?'comment':type,target:type==='take'?targetTake:'',note,text:$('proposedText').value});
          await open('line');
        }finally{if($('sendReview'))$('sendReview').disabled=false}
      };
    }
    for(const b of dialog.querySelectorAll('[data-go]'))b.onclick=async()=>{dialog.close();await select(b.dataset.go);await open('line')};
    for(const b of dialog.querySelectorAll('[data-preview]'))b.onclick=()=>{dialog.close();chooseTake(b.dataset.preview)};
    for(const b of dialog.querySelectorAll('[data-accept],[data-reject]'))b.onclick=async()=>{
      const fields=[...b.closest('article').querySelectorAll('[data-field]:checked')].map(x=>x.dataset.field);
      await api('review',{id,kind:b.dataset.accept?'accept':'reject',target:b.dataset.accept||b.dataset.reject,base:entry.revision,fields});
      dialog.close();await select(id);await open('line');
    }
  }
  $('teamBtn').onclick=()=>open(info.team.me.role==='owner'?'members':'pending');
  $('conversation').onclick=()=>open('line');
})();
(()=>{
  const names={'vox/line':'VoxCPM2 · реплика','vox/fixed':'VoxCPM2 · образец','zonos/line':'ZONOS3 · реплика','zonos/fixed':'ZONOS3 · образец'};
  const roles={'VC_RM':'Рики','LC_AA':'Колби','LC_BB':'Харви','VC_MR':'VC · MR','LC_EE':'LC · EE'};
  const fmt=n=>n==null?'—':num(Math.round(n*1000)/10)+'%';
  let source='',seq=0;
  function reset(){
    seq++;
    const player=$('panelPlayer');
    if(player){player.onended=null;player.pause();player.removeAttribute('src');player.load()}
    if(source)URL.revokeObjectURL(source);
    source='';
    $('modal').classList.remove('comparisonPanel');
  }
  $('modal').addEventListener('close',reset);
  $('panelBtn').onclick=async()=>{
    await save();
    stop();
    const data=await api('compareList'), lines=data.rows.filter(r=>r.mode==='original');
    for (const [mode, title] of [['qwen/fixed','Qwen3-TTS 0.6B · образец'],['qwen/line','Qwen3-TTS 0.6B · реплика']]) {
      if (data.stats['*'][mode]?.n) names[mode]=title;
      else delete names[mode];
    }
    const lookup=new Map(data.rows.map(r=>[r.id+'/'+r.mode,r]));
    const all=Object.keys(data.stats).filter(x=>x!=='*');
    const checked=(data.stats['*']['qwen/fixed']?.n||0)+(data.stats['*']['qwen/line']?.n||0);
    modal('comparison','100 реплик · Сравнение голосов',
      (checked&&checked<2*lines.length?'<p class="note">Qwen3-TTS · проверено '+checked+' из '+(2*lines.length)+' дублей. После завершения серии открой сравнение заново.</p>':'')+
      '<p class="note">Реплика — в синтез передан оригинал этой фразы. Образец — одна постоянная запись для роли. Сходство с голосом оценено по четырём другим оригиналам. Стабильность измерена между репликами одной роли.</p>'+
      '<div class="pair"><select id="panelActor" aria-label="Голос">'+all.map(a=>'<option value="'+esc(a)+'">'+esc(roles[a]||a)+'</option>').join('')+'</select><select id="panelLine" aria-label="Тестовая реплика"></select></div>'+
      '<label>Подбор для роли<select id="panelPolicy"><option value="best">Лучшее сходство каждой реплики</option>'+Object.entries(names).filter(([m])=>data.selection?.['*']?.[m]).map(([m,t])=>'<option value="'+m+'">Сначала '+t+'</option>').join('')+'</select></label>'+
      '<div id="panelBody"></div><div class="panelListen"><audio id="panelPlayer" controls></audio><b id="panelNow"></b><button id="panelSeries" title="Слушать отмеченные звёздочкой дубли после подгонки">Слушать роль подряд</button></div>');
    $('modal').classList.add('comparisonPanel');
    const initial=lines.find(r=>r.id===row?.id);
    if(initial)$('panelActor').value=initial.actor;
    const player=$('panelPlayer');
    const series=$('panelSeries');
    function choice(id){
      const m=$('panelPolicy').value,r=lookup.get(id+'/'+m);
      if(r?.fit_ok&&r.errors===0&&r.margin>0&&r.fit?.ratio>=0.8&&r.fit.ratio<=1.25)return m;
      return data.picks?.[id];
    }
    let queue=[];
    function stopSeries(){
      queue=[];
      series.textContent='Слушать роль подряд';
      player.onended=null;
      player.pause();
      seq++;
    }
    async function listen(id,mode,fit,prefix=''){
      const key=++seq;
      try{
        const blob=await api('compareAudio',{id,mode,fit});
        if(key!==seq)return;
        if(source)URL.revokeObjectURL(source);
        player.src=source=URL.createObjectURL(blob);
        $('panelNow').textContent=prefix+(names[mode]||'Оригинал')+(fit?' · подгонка':'');
        await player.play()
      }catch(e){if(key===seq){stopSeries();$('panelNow').textContent=e.message}}
    }
    series.onclick=()=>{
      if(queue.length){stopSeries();return}
      const actor=$('panelActor').value;
      queue=lines.filter(r=>r.actor===actor&&data.picks?.[r.id]);
      if(!queue.length)return;
      series.textContent='Остановить серию';
      let index=0;
      function next(){
        if(index>=queue.length){stopSeries();return}
        const id=queue[index++].id;
        $('panelLine').value=id;
        viewPanel();
        listen(id,choice(id),true,index+' / '+queue.length+' · ');
      }
      player.onended=next;
      next();
    };
    function viewPanel(){
      const id=$('panelLine').value,actor=$('panelActor').value;
      const base=lookup.get(id+'/original');
      if(!base)return;
      seq++;player.pause();$('panelNow').textContent='';
      const policy=$('panelPolicy').value;
      const selected=data.selection?.[actor]?.[policy];
      series.hidden=!selected?.n;
      const backup=selected&&policy!=='best'?' · Основной вариант '+selected.preferred_count+' · Запасные '+(selected.n-selected.preferred_count):'';
      const summary=selected?'<p class="note">★ К прослушиванию · '+selected.n+' из '+data.stats[actor].original.n+' фраз · Сходство с ролью '+fmt(selected.profile)+' · Стабильность '+fmt(selected.stable)+backup+'</p>':'';
      $('panelBody').innerHTML=summary+'<div class="teamTitle"><p>'+esc(base.text)+'</p><button data-audio="original">Оригинал</button><button id="panelOpen">К реплике</button></div><div class="panelGrid">'+
        Object.entries(names).map(([m,title])=>{
          const r=lookup.get(id+'/'+m),g=data.stats[actor][m];
          return '<article class="panelMatch"><h3>'+title+'</h3>'+(choice(id)===m?'<b class="good" title="Слова совпали до и после подгонки. Темп от 0,8 до 1,25. Приоритет выбранной модели, затем сходство с голосом роли">'+(policy==='best'||policy===m?'Послушать первым':'Запасной дубль')+'</b>':'')+'<div class="note">По роли · '+g.ok+' из '+g.n+' точно · Стабильность '+fmt(g.stable)+'</div>'+
            (r?'<div class="panelScore">Голос <b>'+fmt(r.active?r.profile:null)+'</b> · Оригинал '+fmt(r.active?r.pair:null)+'</div><p class="'+(r.errors?'warn':'good')+'">'+esc(r.heard||r.reason||'Речь не распознана')+'</p>'+
              '<div class="note">'+(r.fit?'Темп '+num(Math.round(r.fit.ratio*100)/100)+'× · '+(r.fit_ok?'слова совпали':'после подгонки есть расхождения'):esc(r.reason||'Без подгонки'))+'</div>'+
              '<div class="panelChoices"><button data-audio="'+m+'">Синтез</button>'+(r.fit?'<button data-audio="'+m+'" data-fit="1">Подгонка</button>'+(info.team.me.role!=='reviewer'?'<button data-add="'+m+'">В дубли</button>':''):'')+'</div>':'<p>Идёт проверка…</p>')+'</article>';
        }).join('')+'</div>';
      $('panelOpen').onclick=async()=>{$('modal').close();await select(id)};
      for(const b of $('panelBody').querySelectorAll('[data-audio]'))b.onclick=()=>{
        stopSeries();
        listen(id,b.dataset.audio,!!b.dataset.fit)
      };
      for(const b of $('panelBody').querySelectorAll('[data-add]'))b.onclick=async()=>{
        b.disabled=true;
        try{
          await api('compareImport',{id,mode:b.dataset.add});
          $('modal').close();await select(id);notice('Запись скопирована в очередь. Оригиналы и выбор для пакета сохранятся.');poll()
        }finally{b.disabled=false}
      };
    }
    function actorChange(){
      const linesForActor=lines.filter(r=>r.actor===$('panelActor').value);
      $('panelLine').replaceChildren(...linesForActor.map((r,i)=>new Option((data.picks?.[r.id]?'★ ':'')+(i+1)+' · '+r.text,r.id)));
      if(initial?.actor===$('panelActor').value)$('panelLine').value=initial.id;
      viewPanel()
    }
    $('panelActor').onchange=()=>{stopSeries();actorChange()};
    $('panelLine').onchange=()=>{stopSeries();viewPanel()};
    $('panelPolicy').onchange=()=>{stopSeries();viewPanel()};
    actorChange();
  };
})();
