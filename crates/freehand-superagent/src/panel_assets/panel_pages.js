(function () {
  'use strict';
  var P = window.SuperAgentPages = window.SuperAgentPages || {};

  function setText(node, text) {
    node.textContent = text === undefined || text === null ? '' : String(text);
    return node;
  }

  function nowOf(ctx) { return ctx.serverNow(); }
  function latestStatus(ticket) {
    return ticket.latestReport ? ticket.latestReport.status : '';
  }
  function reportDetail(ticket, now) {
    var parts = [];
    var report = ticket.latestReport;
    if (report) {
      parts.push(report.status + ': ' + ctxClip(report.summary, 200));
      if (report.conflict) { parts.push('[报告冲突]'); }
      if (report.question) { parts.push('等待回答: ' + ctxClip(report.question, 140)); }
    }
    if (ticket.attention && ticket.attention.question) {
      parts.push('问题: ' + ctxClip(ticket.attention.question, 140));
    }
    if (ticket.delivery) {
      parts.push('交付失败: ' + ctxClip(ticket.delivery.error, 160));
    }
    var elapsed = '';
    if (typeof now === 'number') {
      if (typeof ticket.runningSince === 'number') {
        elapsed = '已运行 ' + relativeText(now - ticket.runningSince);
      } else if (report && typeof report.at === 'number') {
        elapsed = '距报告 ' + relativeText(now - report.at);
      }
    }
    if (elapsed) { parts.push(elapsed); }
    return parts.join(' · ');
  }
  function ctxClip(text, limit) {
    text = String(text === undefined || text === null ? '' : text);
    return text.length > limit ? text.slice(0, limit) + '…' : text;
  }
  function relativeText(seconds) {
    if (!isFinite(seconds) || seconds < 60) { return '不到 1 分钟'; }
    var minutes = Math.floor(seconds / 60);
    if (minutes < 60) { return minutes + ' 分钟'; }
    var hours = Math.floor(minutes / 60);
    var rest = minutes % 60;
    return rest ? hours + ' 小时 ' + rest + ' 分' : hours + ' 小时';
  }
  function ticketActions(ctx, ticket) {
    var box = ctx.el('div', 'actions');
    box.appendChild(ctx.button('详情', '', function () { ctx.openDetail('ticket', ticket.id); }));
    box.appendChild(ctx.button('Stop', 'danger', function (event) {
      if (!window.confirm('停止工单 ' + ticket.id + '？将撤回 Mandate 并结束 Worker。')) { return; }
      ctx.runAction(event.currentTarget, ctx.api('/api/superagent/tickets/' + encodeURIComponent(ticket.id) + '/stop', { method: 'POST' }), 'Stop 失败');
    }));
    var retry = ctx.button('Retry', '', function (event) {
      if (!window.confirm('重试工单 ' + ticket.id + '？将新建一个 Assignment 并续聊同一会话。')) { return; }
      ctx.runAction(event.currentTarget, ctx.api('/api/superagent/tickets/' + encodeURIComponent(ticket.id) + '/retry', { method: 'POST' }), 'Retry 失败');
    });
    if (!ticket.canRetry) { retry.disabled = true; }
    box.appendChild(retry);
    return box;
  }
  function ticketTable(ctx, tickets, now) {
    var grid = ctx.table(['工单', '标题', '阶段', '状态', '最近报告 / 等待原因', '操作']);
    tickets.forEach(function (ticket) {
      grid.appendChild(ctx.row([
        ticket.id,
        ticket.title,
        ticket.stage,
        ticket.state === 'ended' ? ('已结束 · ' + (ticket.outcome || '')) : '开启',
        reportDetail(ticket, now),
        ticketActions(ctx, ticket)
      ]));
    });
    return grid;
  }
  function flowCards(ctx, flow) {
    var box = ctx.el('div', 'flow');
    [
      ['收到', flow.received],
      ['过滤', flow.filtered],
      ['进入判断', flow.triggers],
      ['已研判', flow.judged],
      ['已受理', flow.accepted],
      ['评估中', flow.evaluating],
      ['扣留', flow.held],
      ['丢弃', flow.dropped]
    ].forEach(function (pair) {
      var card = ctx.el('div', 'card');
      card.appendChild(ctx.el('b', '', String(pair[1] === undefined ? 0 : pair[1])));
      card.appendChild(ctx.el('span', 'muted', pair[0]));
      box.appendChild(card);
    });
    return box;
  }
  function healthTable(ctx, health) {
    var grid = ctx.table(['健康项', '状态', '详情', '时间']);
    (health || []).forEach(function (item) {
      grid.appendChild(ctx.row([item.name, item.state, ctx.clip(item.detail, 240), ctx.stamp(item.at)]));
    });
    return grid;
  }
  function problemsList(ctx, problems) {
    var list = ctx.el('ul', 'problems');
    (problems || []).forEach(function (problem) {
      var li = ctx.el('li');
      li.appendChild(ctx.el('span', 'kind', String(problem.kind || '')));
      li.appendChild(ctx.el('span', '', String(problem.detail || '')));
      if (problem.kind === 'eval-unavailable' && problem.decision) {
        var decisionId = problem.decision;
        li.appendChild(ctx.button('标记已处理', '', function (event) {
          if (!window.confirm('把该 unavailable 决策标记为已处理？')) { return; }
          ctx.runAction(event.currentTarget, ctx.api('/api/superagent/decisions/' + encodeURIComponent(decisionId) + '/dismiss', { method: 'POST' }), '标记失败', function () { ctx.toast('已标记'); });
        }));
      } else if (problem.kind === 'delivery-failed' && problem.ticket) {
        var ticketId = problem.ticket;
        li.appendChild(ctx.button('查看工单', '', function () { ctx.openDetail('ticket', ticketId); }));
      }
      list.appendChild(li);
    });
    if (!list.firstChild) { list.appendChild(ctx.el('li', 'muted', '没有系统问题。')); }
    return list;
  }
  P.overview = {
    refresh: function (ctx, overview) {
      var body = ctx.clear(document.getElementById('overview-body'));
      var now = typeof overview.serverNow === 'number' ? overview.serverNow : nowOf(ctx);
      body.appendChild(ctx.el('h3', '', '需要你吗'));
      var stages = ['person/delivery', 'person/answer', 'person/review', 'person/blocked', 'person/failed'];
      var any = false;
      var groups = overview.groups || {};
      stages.forEach(function (stage) {
        var list = groups[stage] || [];
        if (!list.length) { return; }
        any = true;
        body.appendChild(ctx.el('h4', '', stage + '（' + list.length + '）'));
        body.appendChild(ticketTable(ctx, list, now));
      });
      if (!any) { body.appendChild(ctx.el('p', 'muted', '目前没有需要你处理的工单。')); }
      body.appendChild(ctx.el('h3', '', '系统问题（' + ((overview.problems || []).length) + '）'));
      body.appendChild(problemsList(ctx, overview.problems));
      body.appendChild(ctx.el('h3', '', '系统健康'));
      body.appendChild(healthTable(ctx, overview.health));
      var load = overview.load || {};
      body.appendChild(ctx.el('p', 'muted', '运行 ' + load.running + ' / 上限 ' + load.maxWorkers + ' · 排队 ' + load.queued + ' · 空闲 ' + load.idle + ' · 审批门 ' + overview.approval + ' · 策略 ' + String(overview.policyVersion || '').slice(0, 12)));
      body.appendChild(ctx.el('h3', '', '近 24 小时'));
      body.appendChild(flowCards(ctx, overview.flow || {}));
      body.appendChild(ctx.el('h3', '', '工单（' + ((overview.tickets || []).length) + '）'));
      body.appendChild(ticketTable(ctx, overview.tickets || [], now));
      return Promise.resolve();
    }
  };

  P.sources = {
    refresh: function (ctx) {
      var body = ctx.clear(document.getElementById('sources-body'));
      body.appendChild(ctx.el('p', 'muted', '来源配置在「设置 → 来源」里编辑；这里查看状态与 24 小时计数。'));
      return ctx.api('/api/superagent/sources').then(function (result) {
        var grid = ctx.table(['来源', '启用', '状态', '错误', '24 小时（收到 / 过滤 / 丢弃 / 扣留 / 跟进）', '问题', '更新时间', '操作']);
        (result.sources || []).forEach(function (source) {
          var flow = source.flow || {};
          var actions = ctx.el('div', 'actions');
          actions.appendChild(ctx.button('重新应用策略', '', function (event) {
            if (!window.confirm('按当前配置重新应用策略（' + source.id + '）？')) { return; }
            ctx.runAction(event.currentTarget, ctx.api('/api/superagent/policy-sync/' + encodeURIComponent(source.id), { method: 'POST' }), '策略同步失败', function () { ctx.toast('策略已应用'); });
          }));
          grid.appendChild(ctx.row([
            source.id,
            source.enabled ? '是' : '否',
            ctxClip(JSON.stringify(source.state || {}), 140),
            ctxClip(source.error || '', 160),
            String(flow.received || 0) + ' / ' + String(flow.filtered || 0) + ' / ' + String(flow.dropped || 0) + ' / ' + String(flow.held || 0) + ' / ' + String(flow.followup || 0),
            (source.problems || []).join('；'),
            ctx.stamp(source.updatedAt),
            actions
          ]));
        });
        body.appendChild(grid);
      }).catch(function (error) { body.appendChild(ctx.el('p', 'muted', '加载失败: ' + error.message)); });
    }
  };

  var triggerFilter = 'all';
  function threadTable(ctx, threads) {
    var grid = ctx.table(['线程键', '标题', '来源', '最后活动', '订阅', '近 24 小时触发', '评估中', '操作']);
    threads.forEach(function (thread) {
      var subs = thread.subscriptions || [];
      grid.appendChild(ctx.row([
        thread.key,
        thread.title || '（无标题）',
        thread.sourceId,
        ctx.stamp(thread.lastAt),
        String(subs.length),
        String(thread.recentTriggers || 0),
        String(thread.pending || 0),
        ctx.button('查看线程', '', function () { ctx.openDetail('thread', thread.key); })
      ]));
    });
    if (!threads.length) { grid.appendChild(ctx.row(['（空）', '', '', '', '', '', '', ''])); }
    return grid;
  }
  function triggerTable(ctx, triggers) {
    var grid = ctx.table(['触发', '来源', '角色', '处置', '正文', '操作']);
    triggers.forEach(function (trigger) {
      var actions = ctx.el('div', 'actions');
      actions.appendChild(ctx.button('重新评估', '', function (event) {
        if (!window.confirm('把触发 ' + trigger.id + ' 重新送评估？')) { return; }
        ctx.runAction(event.currentTarget, ctx.api('/api/superagent/triggers/' + encodeURIComponent(trigger.id) + '/reevaluate', { method: 'POST' }), '重新评估失败', function (result) {
          ctx.toast('重新评估: ' + (result.outcome || 'ok'));
        });
      }));
      actions.appendChild(ctx.button('重排', '', function (event) {
        if (!window.confirm('把触发 ' + trigger.id + ' 重排进评估队列？')) { return; }
        ctx.runAction(event.currentTarget, ctx.api('/api/superagent/triggers/' + encodeURIComponent(trigger.id) + '/requeue', { method: 'POST' }), '重排失败', function (result) {
          ctx.toast('重排: ' + (result.outcome || '已排队'));
        });
      }));
      grid.appendChild(ctx.row([
        trigger.id,
        trigger.sourceId,
        trigger.actor + ' (' + trigger.actorKind + ')',
        trigger.disposition,
        ctx.clip(trigger.body, 160),
        actions
      ]));
    });
    if (!triggers.length) { grid.appendChild(ctx.row(['（暂无触发）', '', '', '', '', ''])); }
    return grid;
  }
  P.triggers = {
    refresh: function (ctx) {
      var body = ctx.clear(document.getElementById('triggers-body'));
      body.appendChild(ctx.el('p', 'muted', '本地队列：把 JSON 放进 <状态目录>/spool/inbox/ 即可产生触发；GitHub 来源按 pollSeconds 轮询。评测中的线程指仍有 pending 触发的线程。'));
      var bar = ctx.toolbar([]);
      [
        ['subscribed', '已订阅'], ['evaluating', '评估中'], ['recent', '近 24 小时'], ['all', '全部']
      ].forEach(function (pair) {
        var node = ctx.button(pair[1], triggerFilter === pair[0] ? 'primary' : '', function () {
          triggerFilter = pair[0];
          P.triggers.refresh(ctx);
        });
        bar.appendChild(node);
      });
      body.appendChild(bar);
      return Promise.all([
        ctx.api('/api/superagent/threads?filter=' + encodeURIComponent(triggerFilter)),
        ctx.api('/api/superagent/triggers')
      ]).then(function (results) {
        body.appendChild(ctx.el('h3', '', '线程（' + (results[0].threads || []).length + '）'));
        body.appendChild(threadTable(ctx, results[0].threads || []));
        body.appendChild(ctx.el('h3', '', '触发（最近 ' + (results[1].triggers || []).length + '）'));
        body.appendChild(triggerTable(ctx, results[1].triggers || []));
      }).catch(function (error) { body.appendChild(ctx.el('p', 'muted', '加载失败: ' + error.message)); });
    },
    openThread: function (ctx, key) { ctx.openDetail('thread', key); }
  };

  var evalKind = '';
  var evalWindow = false;
  function decisionRow(ctx, decision) {
    var actions = ctx.el('div', 'actions');
    (decision.triggerIds || []).forEach(function (triggerId) {
      actions.appendChild(ctx.button('重新评估', '', function (event) {
        if (!window.confirm('把触发 ' + triggerId + ' 重新送评估？')) { return; }
        ctx.runAction(event.currentTarget, ctx.api('/api/superagent/triggers/' + encodeURIComponent(triggerId) + '/reevaluate', { method: 'POST' }), '重新评估失败', function (result) {
          ctx.toast('重新评估: ' + (result.outcome || 'ok'));
        });
      }));
    });
    if (decision.kind === 'unavailable' && !decision.dismissed) {
      actions.appendChild(ctx.button('标记已处理', '', function (event) {
        if (!window.confirm('把该 unavailable 决策标记为已处理？')) { return; }
        ctx.runAction(event.currentTarget, ctx.api('/api/superagent/decisions/' + encodeURIComponent(decision.id) + '/dismiss', { method: 'POST' }), '标记失败', function () { ctx.toast('已标记'); });
      }));
    }
    return ctx.row([
      decision.id,
      decision.kind + (decision.wouldAccept ? '（建议受理）' : ''),
      decision.strength || '',
      (decision.rules || []).join(', '),
      decision.assessor,
      ctx.clip(decision.reason, 200),
      decision.dismissed ? '已处理' : '',
      ctx.stamp(decision.at),
      actions
    ]);
  }
  function decisionTable(ctx, decisions) {
    var grid = ctx.table(['决策', '类型', '强度', '规则', '评估者', '理由', '已处理', '时间', '操作']);
    (decisions || []).forEach(function (decision) { grid.appendChild(decisionRow(ctx, decision)); });
    if (!(decisions || []).length) { grid.appendChild(ctx.row(['（暂无决策）', '', '', '', '', '', '', '', ''])); }
    return grid;
  }
  function rulesTable(ctx, config) {
    var grid = ctx.table(['规则', '标题', '何时', '启用', '说明']);
    ((config.policy && config.policy.rules) || []).forEach(function (rule) {
      grid.appendChild(ctx.row([rule.id, rule.title, rule.when, rule.enabled ? '是' : '否', ctx.clip(rule.instructions, 160)]));
    });
    return grid;
  }
  function evalQuery() {
    var parts = [];
    if (evalKind) { parts.push('kind=' + encodeURIComponent(evalKind)); }
    if (evalWindow) { parts.push('window=24h'); }
    return parts.length ? ('?' + parts.join('&')) : '';
  }
  P.evals = {
    refresh: function (ctx) {
      var body = ctx.clear(document.getElementById('evals-body'));
      return Promise.all([
        ctx.api('/api/superagent/settings'),
        ctx.api('/api/superagent/decisions' + evalQuery())
      ]).then(function (results) {
        var config = results[0].config || {};
        var evalCfg = config.eval || {};
        body.appendChild(ctx.el('p', 'muted', '接受模式 ' + evalCfg.acceptMode + ' · 研判超时 ' + evalCfg.timeoutSeconds + ' 秒 · 模型 ' + (evalCfg.model || '路由池默认')));
        body.appendChild(ctx.el('h3', '', '启用的规则'));
        body.appendChild(rulesTable(ctx, config));
        var bar = ctx.toolbar([]);
        [['', '全部种类'], ['accept', '受理'], ['ignore', '忽略'], ['unavailable', '不可用']].forEach(function (pair) {
          bar.appendChild(ctx.button(pair[1], evalKind === pair[0] ? 'primary' : '', function () {
            evalKind = pair[0];
            P.evals.refresh(ctx);
          }));
        });
        bar.appendChild(ctx.button(evalWindow ? '仅近 24 小时：开' : '仅近 24 小时：关', evalWindow ? 'primary' : '', function () {
          evalWindow = !evalWindow;
          P.evals.refresh(ctx);
        }));
        body.appendChild(ctx.el('h3', '', '决策（' + ((results[1].decisions || []).length) + '）'));
        body.appendChild(bar);
        body.appendChild(decisionTable(ctx, results[1].decisions || []));
      }).catch(function (error) { body.appendChild(ctx.el('p', 'muted', '加载失败: ' + error.message)); });
    }
  };

  var ticketFilter = 'all';
  function ticketFilterBar(ctx, counts) {
    var bar = ctx.toolbar([]);
    [['all', '全部'], ['open', '开启'], ['person', '需人'], ['working', '工作中'], ['idle', '空闲'], ['ended', '已结束']].forEach(function (pair) {
      var label = pair[1] + '（' + String(counts[pair[0]] === undefined ? 0 : counts[pair[0]]) + '）';
      bar.appendChild(ctx.button(label, ticketFilter === pair[0] ? 'primary' : '', function () {
        ticketFilter = pair[0];
        P.execution.refresh(ctx, null);
      }));
    });
    return bar;
  }
  P.execution = {
    refresh: function (ctx, overview) {
      var body = ctx.clear(document.getElementById('execution-body'));
      var load = (overview && overview.load) || {};
      body.appendChild(ctx.el('p', 'muted', '运行 ' + load.running + ' / 上限 ' + load.maxWorkers + ' · 排队 ' + load.queued + ' · 空闲 ' + load.idle + ' · 审批门 ' + (overview ? overview.approval : '') + ' · 每个工单有独立目录 work/<短名>，Worker 为 freehand-rs -p/--resume --json 子进程。'));
      return ctx.api('/api/superagent/tickets?state=' + encodeURIComponent(ticketFilter)).then(function (result) {
        body.appendChild(ticketFilterBar(ctx, result.counts || {}));
        body.appendChild(ctx.el('h3', '', '工单（' + ((result.tickets || []).length) + '）'));
        body.appendChild(ticketTable(ctx, result.tickets || [], nowOf(ctx)));
      }).catch(function (error) { body.appendChild(ctx.el('p', 'muted', '加载失败: ' + error.message)); });
    }
  };

  function detailTable(ctx, headers, rows) {
    var grid = ctx.table(headers);
    rows.forEach(function (cells) { grid.appendChild(ctx.row(cells)); });
    return grid;
  }
  function inputTable(ctx, inputs) {
    var grid = ctx.table(['输入', '分配', '类型', '人类', '扣留', '正文', '触发', '创建', '交付', '已读']);
    (inputs || []).forEach(function (input) {
      grid.appendChild(ctx.row([
        input.id, input.assignmentId || '', input.kind, input.human ? '是' : '否', input.held ? '是' : '否',
        ctx.clip(input.body, 200), input.triggerId || '', ctx.stamp(input.createdAt),
        input.deliveredAt ? ctx.stamp(input.deliveredAt) : '', input.readAt ? ctx.stamp(input.readAt) : ''
      ]));
    });
    return grid;
  }
  function reportTable(ctx, reports) {
    var grid = ctx.table(['报告', '分配', '状态', '摘要', '问题', '来源', '冲突', '备用状态', '时间']);
    (reports || []).forEach(function (report) {
      grid.appendChild(ctx.row([
        report.id, report.assignmentId, report.status, ctx.clip(report.summary, 240), report.question || '',
        report.source, report.conflict ? '是' : '否', report.altStatus || '', ctx.stamp(report.at)
      ]));
    });
    return grid;
  }
  function assignmentTable(ctx, assignments) {
    var grid = ctx.table(['分配', '状态', '进程', '开始', '结束', '原因']);
    (assignments || []).forEach(function (item) {
      grid.appendChild(ctx.row([
        item.id, item.status, item.pid === null || item.pid === undefined ? '' : String(item.pid),
        item.startedAt ? ctx.stamp(item.startedAt) : '', item.endedAt ? ctx.stamp(item.endedAt) : '', item.endReason || ''
      ]));
    });
    return grid;
  }
  function replyTable(ctx, replies) {
    var grid = ctx.table(['回复', '用途', '渠道', '状态', '尝试', '错误', '正文', '创建', '发送']);
    (replies || []).forEach(function (reply) {
      grid.appendChild(ctx.row([
        reply.id, reply.purpose, reply.channel, reply.state, String(reply.attempts || 0), reply.error || '',
        ctx.clip(reply.body, 200), ctx.stamp(reply.createdAt), reply.sentAt ? ctx.stamp(reply.sentAt) : ''
      ]));
    });
    return grid;
  }
  function threadDetailTable(ctx, threads) {
    var grid = ctx.table(['线程', '标题', '链接', '最后活动', '订阅工单', '只读上下文']);
    (threads || []).forEach(function (thread) {
      grid.appendChild(ctx.row([
        thread.key, thread.title || '', thread.url || '', ctx.stamp(thread.lastAt),
        (thread.subscriptions || []).join(', '), ctx.clip(thread.context || '', 240)
      ]));
    });
    return grid;
  }

  function ticketActionsDetail(ctx, id, ticket) {
    var actions = ctx.el('div', 'actions');
    actions.appendChild(ctx.button('Stop（停止工单）', 'danger', function (event) {
      if (!window.confirm('停止工单 ' + id + '？将撤回 Mandate 并结束 Worker。')) { return; }
      ctx.runAction(event.currentTarget, ctx.api('/api/superagent/tickets/' + encodeURIComponent(id) + '/stop', { method: 'POST' }), 'Stop 失败');
    }));
    var retry = ctx.button('Retry（重试）', '', function (event) {
      if (!window.confirm('重试工单 ' + id + '？将新建一个 Assignment 并续聊同一会话。')) { return; }
      ctx.runAction(event.currentTarget, ctx.api('/api/superagent/tickets/' + encodeURIComponent(id) + '/retry', { method: 'POST' }), 'Retry 失败');
    });
    if (!ticket.canRetry) { retry.disabled = true; }
    actions.appendChild(retry);
    return actions;
  }
  function renderTicketDetail(ctx, id, container) {
    ctx.api('/api/superagent/tickets/' + encodeURIComponent(id)).then(function (view) {
      ctx.clear(container);
      var ticket = view.ticket || {};
      var mandate = view.mandate || ticket.mandate || {};
      container.appendChild(ticketActionsDetail(ctx, id, ticket));
      container.appendChild(ctx.el('h3', '', '基本信息'));
      container.appendChild(detailTable(ctx, ['字段', '值'], [
        ['工单', ticket.id], ['标题', ticket.title], ['状态', ticket.state], ['阶段', ticket.stage],
        ['短名', ticket.shortName], ['来源触发', ticket.originTrigger || ''], ['会话', ticket.sessionId || ''],
        ['工作目录', ticket.workdir], ['创建', ctx.stamp(ticket.createdAt)],
        ['结束', ticket.endedAt ? ctx.stamp(ticket.endedAt) : ''], ['结束者', ticket.endedBy || ''], ['结果', ticket.outcome || ''],
        ['等待人', ticket.waitsForPerson ? '是' : '否'], ['可重试', ticket.canRetry ? '是' : '否'],
        ['注意力', ticket.attention ? ctxClip(JSON.stringify(ticket.attention), 240) : ''],
        ['交付失败', ticket.delivery ? ctxClip(JSON.stringify(ticket.delivery), 240) : '']
      ]));
      container.appendChild(ctx.el('h3', '', '授权（Mandate）'));
      container.appendChild(detailTable(ctx, ['字段', '值'], [
        ['策略版本', mandate.policyVersion || ''], ['强度', mandate.strength || ''], ['依据', mandate.basis || ''],
        ['发送者', mandate.sender || ''], ['来源', mandate.source || ''], ['范围行', mandate.scopeRow || ''],
        ['范围', (mandate.scope || []).join(', ')], ['命中规则', (mandate.rules || []).join(', ')]
      ]));
      container.appendChild(ctx.el('h3', '', '线程与订阅'));
      container.appendChild(threadDetailTable(ctx, view.threads || []));
      var subs = (view.subscriptions || []).map(function (item) { return item.thread + '(' + item.kind + ')'; }).join(', ');
      container.appendChild(ctx.el('p', 'muted', '订阅：' + (subs || '无')));
      container.appendChild(ctx.el('h3', '', '分配（' + ((view.assignments || []).length) + '）'));
      container.appendChild(assignmentTable(ctx, view.assignments));
      container.appendChild(ctx.el('h3', '', '输入（' + ((view.inputs || []).length) + '）'));
      container.appendChild(inputTable(ctx, view.inputs));
      container.appendChild(ctx.el('h3', '', '报告（' + ((view.reports || []).length) + '）'));
      container.appendChild(reportTable(ctx, view.reports));
      container.appendChild(ctx.el('h3', '', '回复（' + ((view.replies || []).length) + '）'));
      container.appendChild(replyTable(ctx, view.replies));
    }).catch(function (error) { ctx.clear(container).appendChild(ctx.el('p', 'muted', '加载失败: ' + error.message)); });
  }

  function renderThreadDetail(ctx, key, container) {
    ctx.api('/api/superagent/thread?key=' + encodeURIComponent(key)).then(function (view) {
      ctx.clear(container);
      var thread = view.thread || {};
      container.appendChild(ctx.el('h3', '', '线程信息'));
      container.appendChild(detailTable(ctx, ['字段', '值'], [
        ['线程键', thread.key], ['来源', thread.sourceId], ['类型', thread.kind], ['仓库', thread.repo || ''],
        ['编号', thread.number || ''], ['标题', thread.title || ''], ['链接', thread.url || ''],
        ['最后活动', ctx.stamp(thread.lastAt)], ['触发数', String(thread.triggerCount || 0)],
        ['近 24 小时触发', String(thread.recentTriggers || 0)], ['评估中', String(thread.pending || 0)]
      ]));
      container.appendChild(ctx.el('h3', '', '订阅工单'));
      var subs = ctx.table(['工单', '标题', '状态', '订阅类型']);
      (thread.subscriptions || []).forEach(function (item) {
        subs.appendChild(ctx.row([item.ticket, item.title, item.state, item.kind]));
      });
      container.appendChild(subs);
      container.appendChild(ctx.el('h3', '', '触发（' + ((view.triggers || []).length) + '）'));
      container.appendChild(triggerTable(ctx, view.triggers || []));
      container.appendChild(ctx.el('h3', '', '决策（' + ((view.decisions || []).length) + '）'));
      container.appendChild(decisionTable(ctx, view.decisions || []));
    }).catch(function (error) { ctx.clear(container).appendChild(ctx.el('p', 'muted', '加载失败: ' + error.message)); });
  }
  P.renderDetail = function (ctx, kind, id, container) {
    if (kind === 'ticket') { renderTicketDetail(ctx, id, container); return; }
    if (kind === 'thread') { renderThreadDetail(ctx, id, container); return; }
    setText(ctx.clear(container).appendChild(ctx.el('p', 'muted')), '未知详情类型：' + kind);
  };

  var settingsState = { revision: null, config: null, history: [], setup: null, built: false };
  function settingsBlock(ctx, key, title, hint) {
    var wrap = ctx.el('div', 'config-block');
    wrap.appendChild(ctx.el('h3', '', title));
    wrap.appendChild(ctx.el('p', 'muted', hint));
    var area = ctx.el('textarea');
    area.rows = 8;
    area.value = JSON.stringify(settingsState.config[key], null, 2);
    wrap.appendChild(area);
    var actions = ctx.el('div', 'actions');
    actions.appendChild(ctx.button('保存本块', 'primary', function (event) {
      if (!window.confirm('保存「' + title + '」？保存后会立即应用到运行中的调度器。')) { return; }
      var parsed;
      try { parsed = JSON.parse(area.value); } catch (e) { ctx.toast('JSON 语法错误: ' + e.message); return; }
      var target = event.currentTarget;
      target.disabled = true;
      ctx.api('/api/superagent/settings/' + encodeURIComponent(key), { method: 'PUT', body: { revision: settingsState.revision, value: parsed } }).then(function (result) {
        settingsState.revision = result.revision;
        settingsState.config = result.config;
        area.value = JSON.stringify(result.config[key], null, 2);
        ctx.toast('「' + title + '」已保存');
      }).catch(function (error) { ctx.toast('保存失败: ' + error.message); }).then(function () { target.disabled = false; });
    }));
    actions.appendChild(ctx.button('恢复为当前值', '', function () {
      area.value = JSON.stringify(settingsState.config[key], null, 2);
    }));
    wrap.appendChild(actions);
    return wrap;
  }
  function promptsBlock(ctx) {
    var wrap = ctx.el('div', 'config-block');
    wrap.appendChild(ctx.el('h3', '', '提示词'));
    wrap.appendChild(ctx.el('p', 'muted', '附加执行要求会追加到 Worker 任务文本；附加评估要求会追加到评估提示词的输出契约之前。保存后立即生效，不改变策略版本。'));
    var prompts = (settingsState.config && settingsState.config.prompts) || { workerExtra: '', assessExtra: '' };
    var workerArea = ctx.el('textarea');
    workerArea.rows = 4;
    workerArea.value = prompts.workerExtra || '';
    var assessArea = ctx.el('textarea');
    assessArea.rows = 4;
    assessArea.value = prompts.assessExtra || '';
    wrap.appendChild(ctx.el('span', 'muted', '附加执行要求（workerExtra）'));
    wrap.appendChild(workerArea);
    wrap.appendChild(ctx.el('span', 'muted', '附加评估要求（assessExtra）'));
    wrap.appendChild(assessArea);
    var previewBox = ctx.el('div');
    var actions = ctx.el('div', 'actions');
    actions.appendChild(ctx.button('预览合成文本', '', function (event) {
      var target = event.currentTarget;
      target.disabled = true;
      ctx.api('/api/superagent/prompts/preview', { method: 'POST', body: { value: { workerExtra: workerArea.value, assessExtra: assessArea.value } } }).then(function (result) {
        ctx.clear(previewBox);
        previewBox.appendChild(ctx.el('h4', '', 'Worker 任务文本预览'));
        previewBox.appendChild(ctx.el('pre', '', result.worker || ''));
        previewBox.appendChild(ctx.el('h4', '', '评估提示词预览'));
        previewBox.appendChild(ctx.el('pre', '', result.assess || ''));
      }).catch(function (error) { ctx.toast('预览失败: ' + error.message); }).then(function () { target.disabled = false; });
    }));
    actions.appendChild(ctx.button('保存提示词', 'primary', function (event) {
      if (!window.confirm('保存提示词设置？保存后立即应用到新的 Worker 与评估调用。')) { return; }
      var target = event.currentTarget;
      target.disabled = true;
      ctx.api('/api/superagent/settings/prompts', { method: 'PUT', body: { revision: settingsState.revision, value: { workerExtra: workerArea.value, assessExtra: assessArea.value } } }).then(function (result) {
        settingsState.revision = result.revision;
        settingsState.config = result.config;
        ctx.toast('提示词已保存');
      }).catch(function (error) { ctx.toast('保存失败: ' + error.message); }).then(function () { target.disabled = false; });
    }));
    wrap.appendChild(actions);
    wrap.appendChild(previewBox);
    return wrap;
  }
  function setupBlock(ctx, wrap) {
    var setup = settingsState.setup || {};
    wrap.appendChild(ctx.el('h3', '', '部署检查（doctor）'));
    wrap.appendChild(ctx.el('p', 'muted', '状态目录 ' + (setup.stateDir || '') + ' · Worker 主目录 ' + (setup.freehandHome || '') + '（来源 ' + (setup.homeSource || '') + '） · 退出码 ' + String(setup.exitCode === undefined ? '' : setup.exitCode) + ' · 错误 ' + String(setup.errors === undefined ? 0 : setup.errors) + ' · 警告 ' + String(setup.warnings === undefined ? 0 : setup.warnings)));
    var grid = ctx.table(['检查项', '级别', '详情', '修复提示']);
    (setup.checks || []).forEach(function (check) {
      grid.appendChild(ctx.row([check.name, check.level, ctx.clip(check.detail, 240), check.fix || '']));
    });
    wrap.appendChild(grid);
    wrap.appendChild(ctx.button('重新检查部署', '', function (event) {
      var target = event.currentTarget;
      target.disabled = true;
      ctx.api('/api/superagent/setup/check', { method: 'POST' }).then(function (result) {
        settingsState.setup = result;
        renderSettings(ctx);
        ctx.toast('部署检查完成');
      }).catch(function (error) { ctx.toast('检查失败: ' + error.message); }).then(function () { target.disabled = false; });
    }));
  }
  function historyBlock(ctx, wrap) {
    wrap.appendChild(ctx.el('h3', '', '保存历史（策略版本）'));
    var grid = ctx.table(['版本', '时间', '策略快照摘要']);
    (settingsState.history || []).forEach(function (item) {
      grid.appendChild(ctx.row([String(item.version || '').slice(0, 16), ctx.stamp(item.at), ctxClip(JSON.stringify(item.snapshot || {}), 240)]));
    });
    if (!(settingsState.history || []).length) { grid.appendChild(ctx.row(['（暂无）', '', ''])); }
    wrap.appendChild(grid);
  }
  function renderSettings(ctx) {
    var body = ctx.clear(document.getElementById('settings-body'));
    var top = ctx.toolbar([]);
    top.appendChild(ctx.button('刷新设置', '', function () {
      settingsState.built = false;
      P.settings.refresh(ctx);
    }));
    body.appendChild(top);
    body.appendChild(ctx.el('p', 'muted', '配置修订号 ' + String(settingsState.revision || '').slice(0, 16) + '。每块单独保存并带修订号乐观锁；保存后写入 superagent.json 并立即应用。'));
    body.appendChild(settingsBlock(ctx, 'sources', '来源（sources）', '启用/禁用来源与 GitHub 连接（repository、cli、pollSeconds、followDays、enabled）。'));
    body.appendChild(settingsBlock(ctx, 'eval', '评估（eval）', 'acceptMode（off/observe/auto）、timeoutSeconds、model、route、contextItems。'));
    body.appendChild(settingsBlock(ctx, 'policy', '策略与规则（policy）', '规则列表与各来源的准入设置（allowed、bots、准入表）。'));
    body.appendChild(settingsBlock(ctx, 'executor', '执行（executor）', 'maxWorkers、timeoutSeconds、root、prepare、blockedCommands、approval（inherit/yolo）、freehandHome、stallSeconds、autoKillStalled、autoRetryTransient。'));
    body.appendChild(settingsBlock(ctx, 'panel', '面板（panel）', 'enabled 与 port（重启守护后生效）。'));
    body.appendChild(promptsBlock(ctx));
    var deploy = ctx.el('div', 'config-block');
    setupBlock(ctx, deploy);
    body.appendChild(deploy);
    var history = ctx.el('div', 'config-block');
    historyBlock(ctx, history);
    body.appendChild(history);
  }
  P.settings = {
    refresh: function (ctx) {
      if (settingsState.built) { return Promise.resolve(); }
      return Promise.all([
        ctx.api('/api/superagent/settings'),
        ctx.api('/api/superagent/settings-history'),
        ctx.api('/api/superagent/setup/check', { method: 'POST' })
      ]).then(function (results) {
        settingsState.revision = results[0].revision;
        settingsState.config = results[0].config;
        settingsState.history = results[1].history || [];
        settingsState.setup = results[2];
        settingsState.built = true;
        renderSettings(ctx);
      }).catch(function (error) {
        var body = ctx.clear(document.getElementById('settings-body'));
        body.appendChild(ctx.el('p', 'muted', '加载失败: ' + error.message));
        body.appendChild(ctx.button('重试', '', function () {
          settingsState.built = false;
          P.settings.refresh(ctx);
        }));
      });
    }
  };
})();
