(function () {
  'use strict';
  var params = new URLSearchParams(window.location.search);
  var urlToken = params.get('token');
  if (urlToken) {
    sessionStorage.setItem('superagent_token', urlToken);
    history.replaceState(null, '', window.location.pathname);
  }
  var API_TIMEOUT_MS = 8000;
  function token() { return sessionStorage.getItem('superagent_token') || ''; }
  var toastTimer = null;
  function toast(message) {
    var node = document.getElementById('toast');
    node.textContent = message;
    node.hidden = false;
    if (toastTimer) { clearTimeout(toastTimer); }
    toastTimer = setTimeout(function () { node.hidden = true; }, 4000);
  }
  function api(path, options) {
    options = options || {};
    var headers = { 'Authorization': 'Bearer ' + token() };
    if (options.body !== undefined) { headers['Content-Type'] = 'application/json'; }
    var controller = typeof AbortController !== 'undefined' ? new AbortController() : null;
    var timer = controller ? setTimeout(function () { controller.abort(); }, API_TIMEOUT_MS) : null;
    return fetch(path, {
      method: options.method || 'GET',
      headers: headers,
      body: options.body === undefined ? undefined : JSON.stringify(options.body),
      signal: controller ? controller.signal : undefined
    }).catch(function (error) {
      throw new Error(error && error.name === 'AbortError' ? '请求超时' : (error && error.message) || '网络错误');
    }).then(function (response) {
      if (timer) { clearTimeout(timer); }
      return response.text().then(function (text) {
        var data = null;
        try { data = text ? JSON.parse(text) : null; } catch (e) { data = { error: text }; }
        if (!response.ok) {
          throw new Error((data && (data.error || data.message)) || ('HTTP ' + response.status));
        }
        return data;
      });
    }, function (error) {
      if (timer) { clearTimeout(timer); }
      throw error;
    });
  }
  function el(tag, className, text) {
    var node = document.createElement(tag);
    if (className) { node.className = className; }
    if (text !== undefined && text !== null) { node.textContent = String(text); }
    return node;
  }
  function clear(node) {
    while (node.firstChild) { node.removeChild(node.firstChild); }
    return node;
  }
  function button(label, className, onClick) {
    var node = el('button', className, label);
    node.type = 'button';
    node.addEventListener('click', onClick);
    return node;
  }
  function clip(text, limit) {
    text = String(text === undefined || text === null ? '' : text);
    return text.length > limit ? text.slice(0, limit) + '…' : text;
  }
  function relative(seconds) {
    if (!isFinite(seconds) || seconds < 60) { return ''; }
    var minutes = Math.floor(seconds / 60);
    if (minutes < 60) { return minutes + ' 分钟'; }
    var hours = Math.floor(minutes / 60);
    var rest = minutes % 60;
    return rest ? hours + ' 小时 ' + rest + ' 分' : hours + ' 小时';
  }
  function stamp(epochSeconds) {
    if (!isFinite(epochSeconds) || !epochSeconds) { return '—'; }
    return new Date(epochSeconds * 1000).toLocaleString();
  }
  function badge(text, kind) { return el('span', 'badge ' + (kind || 'ok'), text); }
  function table(headers) {
    var node = el('table');
    var head = el('tr');
    headers.forEach(function (name) { head.appendChild(el('th', '', name)); });
    node.appendChild(head);
    return node;
  }
  function row(cells) {
    var tr = el('tr');
    cells.forEach(function (cell) {
      if (cell === null || cell === undefined) { return; }
      if (typeof cell === 'object' && cell.nodeType) {
        var td = el('td');
        td.appendChild(cell);
        tr.appendChild(td);
      } else {
        tr.appendChild(el('td', '', cell));
      }
    });
    return tr;
  }
  function toolbar(buttons) {
    var box = el('div', 'toolbar');
    buttons.forEach(function (item) { if (item) { box.appendChild(item); } });
    return box;
  }
  function runAction(target, request, label, onResult) {
    if (target) { target.disabled = true; }
    return request.then(function (result) {
      if (onResult) { onResult(result); }
      return load();
    }).catch(function (error) {
      toast(label + ': ' + error.message);
    }).then(function () {
      if (target) { target.disabled = false; }
    });
  }
  var currentTab = 'overview';
  var lastOverview = null;
  var loading = false;
  var lastRefresh = null;
  var refreshFailed = false;
  function pages() { return window.SuperAgentPages || {}; }
  function serverNow() {
    return lastOverview && typeof lastOverview.serverNow === 'number' ? lastOverview.serverNow : Math.floor(Date.now() / 1000);
  }
  function context() {
    return {
      api: api,
      el: el,
      clear: clear,
      button: button,
      clip: clip,
      relative: relative,
      stamp: stamp,
      badge: badge,
      table: table,
      row: row,
      toolbar: toolbar,
      runAction: runAction,
      toast: toast,
      reload: load,
      goTab: showTab,
      openDetail: openDetail,
      closeDetail: closeDetail,
      serverNow: serverNow
    };
  }
  function renderBadges(overview) {
    var box = clear(document.getElementById('badges'));
    var loadInfo = overview.load || {};
    [
      [overview.paused ? '已暂停' : '调度中', overview.paused ? 'warn' : 'ok'],
      ['负载 ' + loadInfo.running + '/' + loadInfo.maxWorkers + '（排队 ' + loadInfo.queued + ' · 空闲 ' + loadInfo.idle + '）', 'ok'],
      ['审批门 ' + overview.approval, overview.approval === 'yolo' ? 'warn' : 'ok'],
      ['策略 ' + String(overview.policyVersion || '').slice(0, 12), 'info']
    ].forEach(function (pair) { box.appendChild(badge(pair[0], pair[1])); });
    document.getElementById('pause-toggle').textContent = overview.paused ? '恢复调度' : '暂停调度';
    if (overview.problems && overview.problems.length) {
      box.appendChild(badge('问题 ' + overview.problems.length, 'error'));
    }
  }
  function clockLabel(epochSeconds) {
    return new Date(epochSeconds * 1000).toLocaleTimeString();
  }
  function updateRefreshLabel() {
    var node = document.getElementById('last-refresh');
    if (!node) { return; }
    if (refreshFailed) {
      node.textContent = lastRefresh === null ? '刷新失败（尚未成功）' : '刷新失败 · 上次成功 ' + clockLabel(lastRefresh);
    } else {
      node.textContent = lastRefresh === null ? '加载中…' : '上次刷新 ' + clockLabel(lastRefresh);
    }
  }
  function refreshCurrent(overview) {
    var page = pages()[currentTab];
    if (page && typeof page.refresh === 'function') {
      return page.refresh(context(), overview);
    }
    return Promise.resolve();
  }
  function load() {
    if (loading) { return Promise.resolve(); }
    loading = true;
    return api('/api/superagent/overview').then(function (overview) {
      lastOverview = overview;
      lastRefresh = typeof overview.serverNow === 'number' ? overview.serverNow : Math.floor(Date.now() / 1000);
      refreshFailed = false;
      renderBadges(overview);
      updateRefreshLabel();
      return refreshCurrent(overview);
    }).catch(function (error) {
      refreshFailed = true;
      updateRefreshLabel();
      toast('刷新失败: ' + error.message);
    }).then(function () { loading = false; });
  }
  function showTab(tab) {
    if (!pages()[tab]) { tab = 'overview'; }
    currentTab = tab;
    var buttons = document.querySelectorAll('#tabs .tab');
    for (var i = 0; i < buttons.length; i++) {
      buttons[i].setAttribute('aria-selected', buttons[i].getAttribute('data-tab') === tab ? 'true' : 'false');
    }
    var sections = document.querySelectorAll('main .page');
    for (var j = 0; j < sections.length; j++) {
      sections[j].hidden = sections[j].getAttribute('data-page') !== tab;
    }
    closeDetail();
    return load();
  }
  function openDetail(kind, id) {
    var section = document.getElementById('detail');
    var title = document.getElementById('detail-title');
    var body = clear(document.getElementById('detail-body'));
    var renderer = pages().renderDetail;
    if (typeof renderer !== 'function') { toast('详情视图尚未加载'); return; }
    title.textContent = kind === 'ticket' ? ('工单详情 ' + id) : (kind === 'thread' ? ('线程详情 ' + id) : '详情');
    body.appendChild(el('p', 'muted', '加载中…'));
    section.hidden = false;
    renderer(context(), kind, id, body);
  }
  function closeDetail() {
    document.getElementById('detail').hidden = true;
    clear(document.getElementById('detail-body'));
  }
  function openThreadFromSearch(key) {
    showTab('triggers');
    var page = pages().triggers;
    if (page && typeof page.openThread === 'function') { page.openThread(context(), key); }
  }
  function renderSearch(result) {
    var body = clear(document.getElementById('search-body'));
    var ctx = context();
    var groups = [
      ['工单', result.tickets || [], ['工单', '标题', '阶段', '操作'], function (ticket) {
        return row([
          ticket.id,
          ticket.title,
          ticket.stage,
          button('详情', '', function () { openDetail('ticket', ticket.id); })
        ]);
      }],
      ['线程', result.threads || [], ['线程键', '标题', '最后活动', '操作'], function (thread) {
        return row([
          thread.key,
          thread.title || '（无标题）',
          '活动 ' + ctx.stamp(thread.lastAt),
          button('打开线程', '', function () { openThreadFromSearch(thread.key); })
        ]);
      }],
      ['触发', result.triggers || [], ['触发', '角色', '处置', '正文'], function (trigger) {
        return row([
          trigger.id,
          trigger.actor + ' (' + trigger.actorKind + ')',
          trigger.disposition,
          ctx.clip(trigger.body, 140)
        ]);
      }]
    ];
    groups.forEach(function (group) {
      body.appendChild(el('h3', '', group[0] + '（' + group[1].length + '）'));
      if (!group[1].length) {
        body.appendChild(el('p', 'muted', '没有匹配项。'));
        return;
      }
      var grid = ctx.table(group[2]);
      group[1].forEach(function (item) { grid.appendChild(group[3](item)); });
      body.appendChild(grid);
    });
  }
  function runSearch() {
    var input = document.getElementById('search-input');
    var q = (input.value || '').trim();
    if (!q) { toast('请输入搜索词'); return; }
    api('/api/superagent/search?q=' + encodeURIComponent(q)).then(function (result) {
      renderSearch(result);
      document.getElementById('search-results').hidden = false;
    }).catch(function (error) { toast('搜索失败: ' + error.message); });
  }
  document.getElementById('search-form').addEventListener('submit', function (event) {
    event.preventDefault();
    runSearch();
  });
  document.getElementById('search-close').addEventListener('click', function () {
    document.getElementById('search-results').hidden = true;
  });
  document.getElementById('detail-close').addEventListener('click', closeDetail);
  var tabButtons = document.querySelectorAll('#tabs .tab');
  for (var index = 0; index < tabButtons.length; index++) {
    (function (node) {
      node.addEventListener('click', function () { showTab(node.getAttribute('data-tab')); });
    })(tabButtons[index]);
  }
  document.getElementById('pause-toggle').addEventListener('click', function (event) {
    if (!window.confirm('切换调度暂停状态？')) { return; }
    var target = event.currentTarget;
    var paused = target.textContent.indexOf('恢复') === 0;
    runAction(target, api('/api/superagent/executor/pause', { method: 'POST', body: { paused: !paused } }), '切换暂停失败');
  });
  document.addEventListener('visibilitychange', function () {
    if (!document.hidden) { load(); }
  });
  updateRefreshLabel();
  showTab('overview');
  setInterval(function () {
    if (!document.hidden) { load(); }
  }, 5000);
})();
