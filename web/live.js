'use strict';
(()=>{
  const dialog=$('modal'), button=$('liveBtn');
  let latest=null, seen='', requestId=0, polling=false, changing=false;
  const visible=()=>dialog.open&&modalMode==='live';
  const markedKey=v=>v?.marked?[v.marked.seq,v.marked.at_ms,v.marked.id].join('/'):'';
  const missingKey=v=>[v?.session?.pid,v?.session?.misses,v?.session?.connected,v?.session?.connected?'':v?.last?.seq].join('/');
  $('inGame').onclick=()=>{
    clearTimeout(queryTimer);
    $('storyOrder').value='story';$('chapter').value='';$('direct').checked=false;missions();
    $('filter').value='published';$('query').value='';$('bank').value='';
    return search(true,'first');
  };
  $('gaps').onclick=async()=>{
    await button.onclick();
    if(visible())$('liveMissing').open=true;
  };
  const scenes={intro:'Угон и знакомство',cafe:'Кафе',interview:'Первая беседа',fail:'Неудачное ограбление',back:'Продолжение беседы',ext:'Задержание и опека'};
  let clipUrl='',clipRequest=0;
  function releaseClip(){
    ++clipRequest;
    $('clipPlayer')?.pause();
    if(clipUrl)URL.revokeObjectURL(clipUrl);
    clipUrl='';
  }
  dialog.addEventListener('close',releaseClip);
  $('cutscenes').onclick=async()=>{
    stop();
    const clips=await api('sceneList');
    modal('scenes','Дубли в кат-сценах','<div id="sceneLibrary"><select id="sceneName" aria-label="Сцена"></select><input id="sceneQuery" type="search" placeholder="Текст, голос или подача"><audio controls id="clipPlayer"></audio><div id="sceneRows"></div></div>');
    for(const [bank,title] of Object.entries(scenes)){
      const count=clips.filter(c=>c.bank===bank).length;
      if(count)$('sceneName').add(new Option(title+' · '+count,bank));
    }
    const render=()=>{
      releaseClip();
      $('clipPlayer').removeAttribute('src');
      const query=$('sceneQuery').value.toLowerCase().trim();
      const items=clips.filter(c=>c.bank===$('sceneName').value).sort((a,b)=>a.start-b.start);
      $('sceneRows').innerHTML=items.map(c=>{
        const role=({lucia:'Люсия',jason:'Джейсон'})[c.role]||c.role;
        const style=c.tag==='whispers'?'шёпот':c.tag;
        if(![c.text,role,style,c.role].join(' ').toLowerCase().includes(query))return '';
        return '<button class="liveMiss" data-clip="'+esc(c.id)+'"><small>'+clock(c.start/1000)+' · '+esc(role)+(style?' · '+esc(style):'')+'</small><span>'+esc(c.text)+'</span></button>';
      }).join('')||'<p class="note">Нет совпадений</p>';
    };
    $('sceneName').onchange=render;
    $('sceneQuery').oninput=render;
    $('sceneRows').onclick=async e=>{
      const b=e.target.closest('[data-clip]');
      if(!b)return;
      releaseClip();
      const key=clipRequest,blob=await api('sceneAudio',{id:b.dataset.clip});
      if(key!==clipRequest||!b.isConnected)return;
      $('sceneRows').querySelector('.playing')?.classList.remove('playing');
      b.classList.add('playing');
      $('clipPlayer').src=clipUrl=URL.createObjectURL(blob);
      await $('clipPlayer').play();
    };
    render();
  };
  const missingOpen=()=>visible()&&$('liveMissing')?.open;
  let historyKey='', loadingHistory=false;
  function showHistory(log){
    const list=$('liveMissingRows');
    const count=log.items.length;
    $('liveMissingTotals').textContent=log.unique?
      'Без дубля сейчас '+num(log.remaining)+' из '+num(log.unique)+' · воспроизведений '+num(log.total)+(count<log.unique?' · показано '+count:''):
      'Пока нет реплик, которые прозвучали без подмены.';
    $('liveMissingWarning').textContent=[
      log.skipped?'Не удалось прочитать строк журнала · '+num(log.skipped):'',
      log.sceneError?'Не удалось прочитать список катсцен':''
    ].filter(Boolean).join(' · ');
    const top=list.scrollTop, focus=list.contains(document.activeElement)?document.activeElement.dataset.line:null;
    list.innerHTML=log.items.map(item=>{
      const link=item.source==='catalog',tag=link?'button':'div';
      const time=new Date(item.at_ms).toLocaleString('ru-RU',{year:'numeric',month:'short',day:'numeric',hour:'2-digit',minute:'2-digit',second:'2-digit'});
      const label=(log.resolved.includes(item.id)?'Дубль подключён · ':'')+(item.source==='opening'?'Катсцена · ':item.source==='unknown'?'Вне каталога · ':'')+(item.label||item.id);
      return '<'+tag+' class="liveMiss"'+(link?' data-line="'+esc(item.id)+'" title="Открыть реплику"':'')+'>'+
        '<span class="liveMissMeta"><time>'+esc(time)+'</time><span title="Сколько раз прозвучала без подмены">× '+num(item.count)+'</span></span>'+
        '<span>'+esc(item.text||'Русский текст отсутствует')+'</span><small>'+esc(label)+(link?' ↗':'')+'</small></'+tag+'>';
    }).join('');
    list.scrollTop=top;
    if(focus)Array.from(list.children).find(el=>el.dataset.line===focus)?.focus({preventScroll:true});
  }
  async function loadHistory(){
    if(!missingOpen()||loadingHistory)return;
    const pane=$('liveMissing'), key=missingKey(latest);
    loadingHistory=true;
    try{
      const result=await api('liveStatus',{missing:true});
      if(!missingOpen()||pane!==$('liveMissing'))return;
      showHistory(result.missing);
      historyKey=key;
    }catch{
      if(missingOpen()&&pane===$('liveMissing'))$('liveMissingWarning').textContent='Журнал недоступен. Нажми «Обновить», чтобы попробовать снова.';
    }finally{
      loadingHistory=false;
      if(missingOpen()&&pane!==$('liveMissing'))loadHistory();
    }
  }
  function displayEvent(target,event){
    const el=$(target);
    el.disabled=!event||event.label===null;
    el.dataset.line=event?.label!=null?event.id:'';
    const label=el.querySelector('b'), detail=el.querySelector('small');
    if(!event){
      label.textContent=target==='liveMarked'?'Пока нет отметки':'Ещё не слышали реплик';
      detail.textContent=target==='liveMarked'?'В игре нажми Ctrl + Alt + V':'Запусти сцену с отслеживаемой репликой';
      return;
    }
    label.textContent=event.label||event.text||event.scene||event.id;
    const time=new Date(event.at_ms).toLocaleString('ru-RU',{day:'numeric',month:'short',hour:'2-digit',minute:'2-digit',second:'2-digit'});
    detail.textContent=time+' · '+(event.replaced?'подмена':'оригинал')+(event.scene?' · катсцена '+event.scene:event.label===null?' · нет в каталоге':'');
  }
  function events(v){
    latest=v;
    const s=v.session;
    $('gaps').classList.toggle('connected',s.connected);
    $('gaps').textContent=s.connected?'Пропуски · '+num(s.misses):'Пропуски';
    const key=markedKey(v);
    if(visible()){
      $('liveConnection').textContent=s.connected?'Игра подключена · PID '+s.pid:s.pid?'Сеанс завершён · PID '+s.pid:'Прямой связи нет · доступен журнал';
      $('liveStats').textContent=s.pid?'Пропуски за сеанс · '+num(s.misses)+'   /   Пакеты моно · '+num(s.mono)+'   /   В два канала · '+num(s.dual)+'   /   Стерео · '+num(s.stereo)+'   /   Подмена · '+(s.dub_frames/48000).toFixed(1)+' с   /   Позиций · '+num(s.anchors):'Для прямой связи открой студию до запуска игры.';
      $('liveMissNow').hidden=!s.last_miss;
      $('liveMissNow').dataset.line=s.label?s.last_miss:'';
      $('liveMissNow').textContent=s.last_miss?'Последний пропуск · '+(s.text||s.label||s.last_miss):'';
      seen=key;
      displayEvent('liveMarked',v.marked);
      displayEvent('liveLast',v.last);
      $('liveWarning').hidden=!v.eventError;
      if(missingOpen()&&historyKey!==missingKey(v))loadHistory();
    }
    button.classList.toggle('hasMark',Boolean(key&&seen!==key));
    button.title=key&&seen!==key?'Новая отметка из игры':'Отслеживание и подмена в игре';
  }
  async function pollEvents(){
    if(!row||!token||!info||polling||document.hidden||changing||modalMode==='closed')return;
    const key=requestId;
    polling=true;
    try{
      const state=await api('liveStatus');
      if(key===requestId)events(state);
    }catch{
      if(visible())$('liveWarning').hidden=false;
    }finally{polling=false}
  }
  setInterval(pollEvents,2500);
  const controls=(state,id)=>{
    const owner=info.team.me.role==='owner';
    const approved=state.selected&&state.selected===take?.id&&id===row.id;
    const canTrack=row.status==='single';
    const status=state.active?'Дубль опубликован':state.watching?'Отслеживается · оригинал':'Вне отслеживания';
    const hint=!canTrack?'Для этой строки нет однозначного звука.':!owner?'Публиковать дубли и менять отслеживание может владелец.':approved?'Будет опубликован выбранный и принятый дубль.':state.selected?'Для публикации выбери принятый дубль в списке.':'Выбери дубль и нажми «Принять в пакет».';
    $('liveTotals').textContent=num(state.tracked)+' отслеживается  ·  '+num(state.published)+' с подменой';
    const panel=$('liveControls');
    panel.dataset.revision=state.revision;
    panel.dataset.id=id;
    panel.innerHTML='<div class="liveRow"><b>'+esc(row.label||row.wave)+'</b><small class="'+(state.active?'good':'')+'">'+status+'</small></div>'+
      '<p class="note">'+hint+'</p>'+
      (owner?'<div class="liveActions">'+
        (!state.watching&&canTrack?'<button data-action="watch">Отслеживать реплику</button>':'')+
        (state.active?'<button data-action="remove">Вернуть оригинал</button>':'')+
        '<button class="primary" data-action="publish" data-take="'+esc(state.selected||'')+'" '+(canTrack&&approved?'':'disabled')+'>'+(state.active?'Обновить дубль':'Включить дубль')+'</button></div>'+
        '<p class="note">'+(!state.indexed&&!state.watching&&canTrack?'Первое добавление построит индекс Opus. ':'')+'Изменения вступят в силу при следующем воспроизведении. Выбор для пакета остаётся отдельным.</p>'+
        '<button class="wide" data-action="collect">Добавить все готовые индексы</button>'+
        '<p class="note">Новые реплики добавятся без подмены. Опубликованные дубли сохранятся.</p>':'');
    panel.querySelectorAll('button').forEach(el=>{el.disabled=changing||el.disabled});
  };
  async function refresh(){
    if(!visible()||!row)return;
    const id=row.id,key=++requestId;
    const state=await api('liveStatus',{id});
    if(!visible()||key!==requestId||id!==row.id)return;
    controls(state,id);
    events(state);
  }
  button.onclick=async()=>{
    if(!row||!info)return;
    modal('live','Реплики в игре',
      '<div id="livePanel"><div class="liveRow"><span id="liveTotals">Проверяю таблицу…</span><button id="liveRefresh">Обновить</button></div>'+
      '<b id="liveConnection" class="good"></b><div class="note" id="liveStats"></div><button hidden id="liveMissNow" class="wide"></button>'+
      '<p class="note">Отслеживание показывает, какая реплика прозвучала. Подмена воспроизводит утверждённый русский дубль вместо оригинала.</p>'+
      '<div class="liveEvents"><button id="liveMarked" disabled><span>Отметка · Ctrl + Alt + V</span><b>—</b><small></small></button>'+
      '<button id="liveLast" disabled><span>Последняя реплика</span><b>—</b><small></small></button></div>'+
      '<p hidden class="warn" id="liveWarning">Не удалось прочитать событие из игры. Повторяю запрос.</p>'+
      '<details id="liveMissing"><summary>Журнал пропусков</summary>'+
      '<p class="note">Здесь собраны отслеживаемые реплики, которые прозвучали в оригинале. Время последнего случая и число воспроизведений взяты из двух последних файлов журнала.</p>'+
      '<div id="liveMissingTotals" role="status">Загружаю записи…</div><div id="liveMissingWarning" class="warn"></div>'+
      '<div id="liveMissingRows"></div></details>'+
      '<h3>Текущая реплика</h3><div id="liveControls"></div>'+
      '<details><summary>Как подключить VIctory</summary><p>Открой Play-Voice.cmd в папке студии. Для своего способа запуска укажи в VICTORY_VOICE_DIR полный путь к каталогу live. Перезапуск после каждой публикации не нужен.</p>'+
      (info.root?'<code>VICTORY_VOICE_DIR='+esc(info.root+'\\live')+'</code>':'')+
      '<p>Нажми Ctrl + Alt + V в игре, затем выбери отметку здесь. Студия сохранит черновик и откроет нужную реплику. Время события показывает, когда оно произошло, даже если игра уже закрыта.</p></details></div>');
    if(latest)events(latest);
    $('liveMissing').ontoggle=()=>{if(missingOpen())loadHistory()};
    $('liveRefresh').onclick=()=>{loadHistory();return refresh()};
    $('livePanel').onclick=async e=>{
      const target=e.target.closest('button');
      if(!target||target.disabled)return;
      if(target.dataset.line){
        const id=target.dataset.line;
        await save();
        if(!visible()||dirty||entry?.conflict)return;
        dialog.close();
        await select(id);
        return;
      }
      if(!target.dataset.action||changing)return;
      const {id,revision}=$('liveControls').dataset, action=target.dataset.action;
      const chosen=target.dataset.take;
      if(id!==row.id||action==='publish'&&chosen!==take?.id){await refresh();return}
      changing=true;
      ++requestId;
      $('liveControls').querySelectorAll('button').forEach(el=>el.disabled=true);
      target.textContent=action==='collect'?'Собираю индексы…':'Обновляю подмену…';
      try{
        const state=await api('live',{action,id,revision,take:chosen});
        historyKey='';
        changing=false;
        if(visible()&&row.id===id){controls(state,id);events(state)}
        notice(({watch:'Реплика отслеживается',collect:'Готовые индексы добавлены',publish:'Дубль опубликован для игры',remove:'Оригинал восстановлен'})[action]);
      }catch(err){
        changing=false;
        notice(err.message,true);
        await refresh();
      }
    };
    await refresh();
  };
})();
