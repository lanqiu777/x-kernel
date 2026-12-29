import { useEffect, useMemo, useState } from 'react'
import { ChevronRight, Search } from 'lucide-react'
import { CopyButton } from './Article'
import type { Agent, ToolSpan } from './domain'
import { callStatus, elapsed } from './inspection'
import {
  budgetSummary,
  usd,
  duration,
  metrics,
  recentCalls,
  totalTokens,
  type ModelCall,
} from './modelTrace'
import { ReasoningPreview } from './ReasoningPreview'

const format = (n: number | null) => n?.toLocaleString('zh-CN') ?? '—'
const time = (ms: number | null) => (ms == null ? '—' : elapsed(ms))
const kinds = ['running', 'completed', 'failed', 'interrupted'] as const

function Identifier({ name, value }: { name: string; value: string }) {
  if (!value) return null
  return (
    <div className="trace-id">
      <small>{name}</small>
      <code>{value}</code>
      <CopyButton read={() => value} />
    </div>
  )
}

const roundKey = (t: ToolSpan | ModelCall) => [t.agent, t.turn, t.round].join('-')

function CallRow({ row, now, tools: matches }: { row: ModelCall; now: number; tools?: ToolSpan[] }) {
  const usage = row.usage
  return (
    <details className="model-call" data-state={row.status}>
      <summary>
        <div>
          <strong>{row.model}</strong>
          <small>
            #{row.agent} · 回合 {row.turn + 1} / 轮次 {row.round + 1} · {row.tools.length} 项工具
          </small>
        </div>
        <div>
          <span>
            {callStatus[row.status]} · {time(duration(row, now))}
          </span>
          <small>{format(totalTokens(row))} tokens</small>
        </div>
        <ChevronRight />
      </summary>
      <div className="call-detail">
        <small>
          {new Date(row.started_ms).toLocaleString('zh-CN')} · {row.provider} · {row.protocol} ·{' '}
          {row.stream ? '流式' : '非流式'}
        </small>
        {row.error && <p className="access-error">{row.error}</p>}
        <dl>
          <div>
            <dt>首 token</dt>
            <dd>{time(row.first_token_ms)}</dd>
          </div>
          <div>
            <dt>输入</dt>
            <dd>{format(usage.input)}</dd>
          </div>
          <div>
            <dt>输出</dt>
            <dd>{format(usage.output)}</dd>
          </div>
          <div>
            <dt>推理强度</dt>
            <dd>{row.effort === 'none' ? '关闭' : (row.effort ?? '默认')}</dd>
          </div>
          <div>
            <dt>缓存输入</dt>
            <dd>{format(usage.cached_input)}</dd>
          </div>
          <div>
            <dt>推理 tokens</dt>
            <dd>{format(usage.reasoning)}</dd>
          </div>
          <div>
            <dt>本轮估算费用</dt>
            <dd>{usd(row.cost_microusd)}</dd>
          </div>
          <div>
            <dt>保留完整历史</dt>
            <dd>{format(row.context?.retained ?? null)}</dd>
          </div>
          <div>
            <dt>压缩 / 省略</dt>
            <dd>
              {row.context
                ? row.context.compressed + ' / ' + (row.context.omitted - row.context.compressed)
                : '—'}
            </dd>
          </div>
        </dl>
        {!!row.context?.omitted && (
          <small>
            本轮用 {format(row.context.summary_bytes)} 字节摘录了 {row.context.compressed}{' '}
            条历史，其余省略内容仍保存在本地。
          </small>
        )}
        <strong>本轮提供的工具</strong>
        <div className="tool-tags">
          {row.tools.map((name) => (
            <code key={name}>{name}</code>
          ))}
          {row.search && <code>web_search · 服务端</code>}
          {!row.tools.length && !row.search && <small>无</small>}
        </div>
        {matches && matches.length > 0 && (
          <>
            <strong>本轮调用</strong>
            {matches.map((t) => (
              <div className="between" key={t.id}>
                <code>{t.name}</code>
                <small>{callStatus[t.status]}</small>
              </div>
            ))}
          </>
        )}
        {row.agent === 1 && row.summary && <ReasoningPreview text={row.summary} caption="服务返回" />}
        <div>
          <Identifier name="Trace ID" value={row.trace_id} />
          <Identifier name="Span ID" value={row.span_id} />
        </div>
      </div>
    </details>
  )
}

function SessionBudget({ calls }: { calls: ModelCall[] }) {
  const budget = budgetSummary(calls)
  if (!budget.priced && budget.tokenLimit == null && budget.costLimit == null) return null
  return (
    <section className="session-budget" aria-label="会话预算">
      <strong>全会话 · 用量与预算</strong>
      <dl>
        <div>
          <dt>已报告 tokens</dt>
          <dd>{format(budget.tokens)}</dd>
        </div>
        <div>
          <dt>Token 上限</dt>
          <dd>{format(budget.tokenLimit)}</dd>
        </div>
        <div>
          <dt>已估算费用</dt>
          <dd>{usd(budget.cost)}</dd>
        </div>
        <div>
          <dt>费用上限</dt>
          <dd>{usd(budget.costLimit)}</dd>
        </div>
      </dl>
      <small>
        按最近一次请求的上限显示。已估算 {budget.priced} / {calls.length}{' '}
        次请求，未计入预留或未知费用。实际收费以服务账单为准。
      </small>
    </section>
  )
}

type Props = {
  calls: ModelCall[]
  agents: Agent[]
  selected: number | null
  select: (id: number | null) => void
  tools?: ToolSpan[]
}

export function ModelRequests({ calls, agents, selected, select, tools }: Props) {
  const [status, setStatus] = useState('')
  const [search, setSearch] = useState('')
  const [now, setNow] = useState(Date.now)
  const grouped = useMemo(() => {
    const byRound = new Map<string, ToolSpan[]>()
    for (const tool of tools ?? []) {
      const key = roundKey(tool)
      const group = byRound.get(key)
      if (group) group.push(tool)
      else byRound.set(key, [tool])
    }
    return byRound
  }, [tools])
  const rows = useMemo(
    () => recentCalls(calls, selected, status, search),
    [calls, selected, status, search],
  )
  const stats = metrics(rows)
  const running = rows.some((row) => row.status === 'running')
  useEffect(() => {
    if (!running) return
    const timer = setInterval(() => setNow(Date.now()), 500)
    return () => clearInterval(timer)
  }, [running])
  if (!calls.length)
    return <div className="inspect-note">暂无模型请求记录。旧版会话可能没有此数据。</div>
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
          {kinds.map((kind) => (
            <option key={kind} value={kind}>
              {callStatus[kind]}
            </option>
          ))}
        </select>
        <label>
          <Search />
          <input
            type="search"
            aria-label="搜索模型请求"
            placeholder="模型、工具或 Trace ID"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </label>
      </div>
      <div className="records model-records">
        <SessionBudget calls={calls} />
        {rows.length === 0 ? (
          <div className="inspect-note">
            没有匹配的请求。
            <button
              onClick={() => {
                setStatus('')
                setSearch('')
                select(null)
              }}
            >
              清空筛选
            </button>
          </div>
        ) : (
          <>
            <dl>
              <div>
                <dt>请求数</dt>
                <dd>{rows.length}</dd>
              </div>
              <div>
                <dt>失败或中断</dt>
                <dd>{stats.failures}</dd>
              </div>
              <div>
                <dt>平均首 token</dt>
                <dd>{time(stats.latency)}</dd>
              </div>
              <div>
                <dt>已报告 tokens</dt>
                <dd>{format(stats.tokens)}</dd>
              </div>
            </dl>
            <small>当前筛选中有 {stats.measured} 条用量记录。未报告的值显示为 —。</small>
            {rows.map((row) => (
              <CallRow
                row={row}
                key={row.span_id || roundKey(row)}
                now={now}
                tools={grouped.get(roundKey(row))}
              />
            ))}
          </>
        )}
      </div>
    </>
  )
}
