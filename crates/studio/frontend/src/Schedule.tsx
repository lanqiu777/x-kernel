import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { request } from './api'
import type { Detail, Trace } from './domain'
import { labels } from './domain'
import { CopyButton } from './Article'
import './schedule.css'

type Source = {
  id: number
  agent: number
  turn: number
  kind: string
  trace_id: string
  span_id: string
}
type Decision = Source & {
  active: number
  ready: number
  inbox: number
  time: number
  elapsed_ms: number | null
  targets: number[]
  causes: Source[]
  status: keyof typeof labels
  checkpoint: number
}
const names: Record<string, string> = {
  dispatch: '开始执行',
  replay: '恢复调度',
  user: '用户消息',
  pause: '暂停',
  resume: '继续',
  cancel: '取消',
  delegate: '委派并等待',
  spawn: '创建成员',
  send: '发送消息',
  join: '等待汇合',
  inspect: '查询成员',
  list: '成员列表',
  rejected: '请求被拒绝',
  cancel_child: '取消下级',
  timeout: '步骤超时',
  failed: '步骤失败',
  finish: '提交回答',
  wait: '等待消息',
  exhausted: '步骤预算耗尽',
  aborted: '中断执行',
  continue: '继续调度',
}
function label(row: Source) {
  return `#${row.agent} · 第 ${row.turn + 1} 回合 · ${names[row.kind] ?? row.kind}`
}

export function Schedule({
  detail,
  events,
  error,
}: {
  detail: Detail
  events?: Trace[]
  error?: Error | null
}) {
  const [raw, setRaw] = useState(false)
  const [member, select] = useState(0)
  const [focused, focus] = useState(0)
  const { data, error: problem } = useQuery({
    queryKey: ['schedule', detail.id, detail.status, detail.updated],
    queryFn: ({ signal }) =>
      request<Decision[]>('sessions/' + encodeURIComponent(detail.id) + '/schedule', signal),
    refetchInterval: detail.status === 'running' ? 1200 : false,
  })
  function jump(id: number) {
    select(0)
    focus(id)
    requestAnimationFrame(() => document.getElementById('decision-' + id)?.focus())
  }
  const rows = data?.filter((r) => !member || r.agent === member || r.targets.includes(member)).reverse()
  return (
    <>
      <div className="inspect-filters lineage">
        <button aria-pressed={!raw} onClick={() => setRaw(false)}>
          调度链路
        </button>
        <button aria-pressed={raw} onClick={() => setRaw(true)}>
          原始事件
        </button>
        {!raw && (
          <select
            value={member}
            aria-label="筛选调度成员"
            onChange={(e) => select(Number(e.target.value))}
          >
            <option value="0">所有成员</option>
            {detail.agents.map((a) => (
              <option key={a.id} value={a.id}>
                #{a.id} · {a.role}
              </option>
            ))}
          </select>
        )}
      </div>
      <div className="records">
        {raw
          ? (error?.message ??
            (!events
              ? '正在加载…'
              : !events.length
                ? '暂无事件'
                : [...events].reverse().map((e) => (
                    <div className="record" key={e.seq}>
                      <code>
                        #{e.seq} · {e.event}
                      </code>
                      <small>
                        {new Date(e.time * 1000).toLocaleTimeString('zh-CN')}
                        {e.agent ? ' · Agent #' + e.agent + ' · 第 ' + (e.turn + 1) + ' 回合' : ''}
                      </small>
                    </div>
                  ))))
          : (problem?.message ??
            (!rows
              ? '正在加载…'
              : !rows.length
                ? '暂无调度记录，可查看原始事件。'
                : rows.map((row) => (
                    <div
                      key={row.id}
                      id={'decision-' + row.id}
                      tabIndex={-1}
                      className="record decision"
                      data-focus={focused === row.id}
                    >
                      <div className="between">
                        <strong>{label(row)}</strong>
                        <small>{new Date(row.time * 1000).toLocaleTimeString('zh-CN')}</small>
                      </div>
                      <span>
                        {labels[row.status]}
                        {row.elapsed_ms != null && ' · ' + row.elapsed_ms + ' ms'} · 执行中 {row.active}{' '}
                        · 排队 {row.ready} · 收件箱 {row.inbox}
                      </span>
                      {!!row.targets.length && (
                        <span>关联成员 {row.targets.map((n) => '#' + n).join('、')}</span>
                      )}
                      {!!row.causes.length && (
                        <div className="sources">
                          <small>触发来源</small>
                          {row.causes.map((c) => (
                            <button key={c.id} onClick={() => jump(c.id)}>
                              {label(c)}
                            </button>
                          ))}
                        </div>
                      )}
                      <details>
                        <summary>检查点 #{row.checkpoint} · 追踪标识</summary>
                        <div className="trace-id">
                          <small>Trace ID</small>
                          <code>{row.trace_id}</code>
                          <CopyButton read={() => row.trace_id} />
                        </div>
                        <div className="trace-id">
                          <small>Span ID</small>
                          <code>{row.span_id}</code>
                          <CopyButton read={() => row.span_id} />
                        </div>
                      </details>
                    </div>
                  ))))}
      </div>
    </>
  )
}
