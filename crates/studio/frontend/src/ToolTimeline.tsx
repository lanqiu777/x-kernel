import { useEffect, useState } from 'react'
import { ArrowDownUp, Search, Wrench } from 'lucide-react'
import type { Agent, ToolSpan } from './domain'
import { callStatus, elapsed, filterCalls, scaleCalls } from './inspection'

const kinds = { tool: '工具', team: '团队动作', skill: '技能' }
const clock = new Intl.DateTimeFormat('zh-CN', {
  hour12: false,
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
  fractionalSecondDigits: 3,
})

type Props = {
  hint?: string
  agents: Agent[]
  selected: number | null
  select: (agent: number | null) => void
  calls: ToolSpan[]
}

export function ToolTimeline({ hint, agents, selected, select, calls }: Props) {
  const [search, setSearch] = useState('')
  const [status, setStatus] = useState('')
  const [recent, setRecent] = useState(false)
  const [now, setNow] = useState(Date.now)
  const running = calls.some((call) => call.status === 'running')
  useEffect(() => {
    if (!running) return
    const timer = setInterval(() => setNow(Date.now()), 500)
    return () => clearInterval(timer)
  }, [running])
  const results = filterCalls(calls, selected, status, search)
  const { extent, rows } = scaleCalls(results, now)
  const byId = new Map(agents.map((a) => [a.id, a.role]))
  if (!calls.length)
    return (
      <div className="inspect-note">
        <Wrench />
        <p>暂无调用记录</p>
        <small>{hint ?? '这里会显示工具、技能与团队动作。'}</small>
      </div>
    )
  return (
    <>
      <div className="inspect-filters">
        <select
          aria-label="按成员筛选"
          value={selected ?? ''}
          onChange={(e) => select(e.target.value ? Number(e.target.value) : null)}
        >
          <option value="">全部成员</option>
          {agents.map((a) => (
            <option key={a.id} value={a.id}>
              {a.role} #{a.id}
            </option>
          ))}
        </select>
        <select aria-label="按状态筛选" value={status} onChange={(e) => setStatus(e.target.value)}>
          <option value="">全部状态</option>
          {Object.entries(callStatus).map(([value, text]) => (
            <option key={value} value={value}>
              {text}
            </option>
          ))}
        </select>
        <label>
          <Search />
          <input
            type="search"
            value={search}
            placeholder="搜索调用名称"
            aria-label="搜索调用名称"
            onChange={(e) => setSearch(e.target.value)}
          />
        </label>
      </div>
      <div className="between time-axis">
        <small>
          共 {rows.length} 条{rows.length > 0 && ' · 时间跨度 ' + elapsed(extent)}
        </small>
        <button onClick={() => setRecent(!recent)}>
          <ArrowDownUp />
          {recent ? '最新在前' : '最早在前'}
        </button>
      </div>
      <div className="records tool-timeline">
        {!rows.length && (
          <div className="inspect-note">
            <p>没有匹配的调用</p>
            <button
              onClick={() => {
                setSearch('')
                setStatus('')
                select(null)
              }}
            >
              清空筛选
            </button>
          </div>
        )}
        {(recent ? rows.reverse() : rows).map(({ call, duration, offset, width }) => (
          <div className="record tool-call" key={call.id} data-state={call.status}>
            <div className="between">
              <code>{call.name}</code>
              <span>
                {callStatus[call.status]} · {elapsed(duration)}
              </span>
            </div>
            <svg width="100%" height="8" aria-hidden="true" focusable="false">
              <rect
                x={Math.min(offset, 99) + '%'}
                width={Math.max(1, width) + '%'}
                height="8"
                rx="4"
                fill="currentColor"
              />
            </svg>
            <div className="between">
              <small>
                {kinds[call.kind]} · {byId.get(call.agent) ?? 'Agent'} #{call.agent} · 回合{' '}
                {call.turn + 1} / 轮次 {call.round + 1}
              </small>
              <small title={new Date(call.started_ms).toLocaleString('zh-CN')}>
                {clock.format(call.started_ms)}
              </small>
            </div>
          </div>
        ))}
      </div>
    </>
  )
}
