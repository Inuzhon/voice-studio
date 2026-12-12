// Same mint A / gold B convention as the transport. Values below are measured
// on the final timeline, so the scrub position maps to either track directly.
(() => {
  'use strict';
  let mode = 'pitch', expanded = false;
  const number = (v, suffix = '') => Number.isFinite(v) ? v.toLocaleString('ru-RU') + suffix : '—';
  const delay = v => (v > 0 ? '+' : '') + number(v, ' мс');
  const point = (v, pitch) => Number.isFinite(v)
    ? (v > 0 ? '+' : '') + number(pitch ? v / 10 : v, pitch ? ' пт' : ' дБ') : '—';

  function chart(a, b, pitch) {
    const n = Math.min(a.length, b.length, 64);
    if (!n) return '';
    const unit = 640 / n;
    const scale = Math.max(pitch ? 60 : 12, ...a.slice(0,n).map(Math.abs), ...b.slice(0,n).map(Math.abs));
    const y = v => (34 - 29 * v / scale).toFixed(2);
    let svg = '<svg aria-hidden="true" viewBox="0 0 640 68" preserveAspectRatio="none">';
    for (let i = 0; i < n; i++) {
      const gap = Number.isFinite(a[i]) !== Number.isFinite(b[i]);
      const apart = !gap && Math.abs(a[i] - b[i]) >= (pitch ? 30 : 6);
      if (apart || (!pitch && gap)) {
        svg += '<rect fill="#f5897f22" x="'+(i*unit)+'" width="'+(unit+0.25)+'" height="68"/>';
      }
    }
    svg += '<path d="M0 34H640 M160 0V68 M320 0V68 M480 0V68" stroke="#ffffff26" stroke-width="1" stroke-dasharray="3 4"/>';
    for (const [data, color] of [[a, 'var(--mint)'], [b, 'var(--gold)']]) {
      let path = '', pen = false;
      for (let i = 0; i < n; i++) {
        if (!Number.isFinite(data[i])) { pen = false; continue; }
        const x = (i + 0.5) * unit;
        path += (pen ? 'L' : 'M') + x + ' ' + y(data[i]);
        if (!pen && !Number.isFinite(data[i+1])) path += 'h0.7';
        pen = true;
      }
      svg += '<path d="'+path+'" stroke="'+color+'" vector-effect="non-scaling-stroke" stroke-linecap="round" stroke-linejoin="round" fill="none"/>';
    }
    return svg+'</svg>';
  }

  function table(a, b) {
    const cells = [
      ['Вступление', 'start_ms', ' мс', 120],
      ['Конец звука', 'end_ms', ' мс', 120],
      ['Активный звук', 'active_ms', ' мс', 220],
      ['Пауз от 120 мс', 'pauses', '', 1],
      ['Всего в паузах', 'pause_ms', ' мс', 180],
      ['Медиана тона', 'median_hz', ' Гц', 40],
      ['Размах тона', 'range_st', ' пт', 3],
      ['Динамика', 'range_db', ' дБ', 6]
    ];
    return '<table><thead><tr><th>Измерение</th><th class="d-a">Оригинал</th><th class="d-b">Дубль</th><th>Разница</th></tr></thead><tbody>'
      + cells.map(([title, key, suffix, threshold]) => {
        const delta = Number.isFinite(a[key]) && Number.isFinite(b[key])
          ? Math.round((b[key]-a[key])*10)/10 : null;
        return '<tr><th scope="row">'+title+'</th><td>'+number(a[key],suffix)+'</td><td>'
          +number(b[key],suffix)+'</td><td class="'+(Math.abs(delta)>=threshold?'d-alert':'')+'">'
          +(delta>0?'+':'')+number(delta,suffix)+'</td></tr>';
      }).join('') + '</tbody></table>';
  }

  window.renderDelivery = t => {
    const box = document.getElementById('delivery');
    if (!box) return;
    box.replaceChildren();
    const d = t?.delivery;
    if (!d) return;
    const a = d.original, b = d.take;
    const pitch = mode === 'pitch';
    const start = a.start_ms != null && b.start_ms != null ? b.start_ms - a.start_ms : null;
    const available = pitch ? d.contour != null : d.dynamics != null;
    const metric = pitch ? 'median_hz' : 'range_db';
    const suffix = pitch ? ' Гц' : ' дБ';
    const unit = pitch ? 'Высота от медианы в полутонах' : 'Уровень от медианы в дБ';
    const first = a[mode], second = b[mode];
    const skews = [];
    if (Math.abs(start) >= 100) skews.push('Вступление '+delay(start));
    if (Math.abs(b.pause_ms-a.pause_ms) >= 120) skews.push('Паузы '+delay(b.pause_ms-a.pause_ms));
    if (!available) skews.push(pitch ? 'Мало участков с устойчивым тоном' : 'Мало общего звучания');
    box.innerHTML = '<div class="d-head"><div class="d-tabs">'
      +'<button type="button" aria-pressed="'+pitch+'">Интонация</button>'
      +'<button type="button" aria-pressed="'+(!pitch)+'">Динамика</button></div>'
      +'<div class="d-keys" title="'+(pitch?'Медиана основного тона':'Размах уровня')+'">'
      +'<span class="d-a">A '+number(a[metric], suffix)+'</span>'
      +'<span class="d-b">B '+number(b[metric], suffix)+'</span></div></div>'
      +'<div class="d-plot" title="'+unit+'. Нажми, чтобы перейти к этому месту на дорожке.">'
      +chart(first,second,pitch)+'<i hidden></i><output hidden></output></div>'
      +'<details><summary><span class="'+(skews.length?'d-alert':'')+'">'
      +(skews.join(' · ') || (d.mismatch_ms ? 'Звук и паузы расходятся на '+number(d.mismatch_ms,' мс') : 'Паузы совпадают'))
      +'</span><b>Детали</b></summary>'+table(a,b)
      +'<p>Линии показывают отклонения от медианы каждой записи. Пт — полутоны. Розовым выделены расхождения от 3 полутонов или 6 дБ и паузы на одной дорожке в режиме динамики. Разрыв линии тона означает, что высоту не удалось измерить.</p>'
      +'<p>Длительность участков, где звучит только одна дорожка, — '+number(d.mismatch_ms,' мс')+'. Размах измерен между 10-м и 90-м процентилями. Для шёпота, шума и музыки сверь результат на слух.</p>'
      +'</details>';
    box.querySelectorAll('button').forEach((btn, i) => {
      btn.onclick = () => {
        mode = i ? 'energy' : 'pitch';
        window.renderDelivery(t);
        box.querySelectorAll('button')[i].focus({preventScroll:true});
      };
    });
    const more = box.querySelector('details');
    more.open = expanded;
    more.ontoggle = () => { if (more.isConnected) expanded = more.open; };
    const plot = box.querySelector('.d-plot'), tip = plot.querySelector('output'), bar = plot.querySelector('i');
    const position = e => {
      const rect = plot.getBoundingClientRect();
      return Math.max(0, Math.min(0.99999, (e.clientX-rect.left)/rect.width));
    };
    plot.onpointermove = e => {
      const p = position(e);
      const i = Math.floor(p*first.length);
      tip.textContent = number(Math.round(a.duration_ms*p),' мс')+' · A '+point(first[i],pitch)+' · B '+point(second[i],pitch);
      bar.hidden = tip.hidden = false;
      bar.style.left = (p*100)+'%';
      tip.style.left = Math.max(0, Math.min(plot.clientWidth-tip.offsetWidth,p*plot.clientWidth-tip.offsetWidth/2))+'px';
    };
    plot.onpointerleave = () => { bar.hidden = tip.hidden = true; };
    plot.onclick = e => {
      if (typeof paint !== 'function') return;
      cursor = position(e)*a.duration_ms/1000;
      paint();
      if (!player.paused) play(focus,true);
    };
  };
})();
