import { useState } from 'react'
import { Bot, ChevronDown, ChevronRight, MessagesSquare, Network, Search, Wrench } from 'lucide-react'
import { labels, recipients, terminal, type Detail } from './domain'
import { topology, type Member } from './inspection'

type Props = { detail: Detail; target: (id: number) => void; inspect: (id: number) => void }

export function AgentTree({ detail, target, inspect }: Props) {
  const [query, setQuery] = useState('')
  const [collapsed, setCollapsed] = useState(new Set<number>())
  const roots = topology(detail.agents, query)
  const available = new Set(recipients(detail).map((a) => a.id))
  const searching = !!query.trim()

  function toggle(id: number) {
    setCollapsed((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  function branch({ agent, children, matched }: Member) {
    const { id, parent, role, turns } = agent
    const state = agent.paused && !terminal(agent.status) ? 'paused' : agent.status
    const expanded = searching || !collapsed.has(id)
    return (
      <li key={id}>
        <div className="record agent-node" data-context={!matched}>
          <div className="node-title">
            <span className="node-avatar">{parent === null ? <Network /> : <Bot />}</span>
            <strong>
              {role} #{id}
            </strong>
            <span className="node-state" data-state={state}>
              {labels[state]}
            </span>
          </div>
          <small>
            {parent === null ? '主 Agent' : '上级 #' + parent} · 已执行 {turns} 回合
          </small>
          <div className="node-actions">
            {!!children.length && !searching && (
              <button
                type="button"
                aria-expanded={expanded}
                aria-label={(expanded ? '折叠' : '展开') + '成员 #' + id + ' 的子任务'}
                onClick={() => toggle(id)}
              >
                {expanded ? <ChevronDown /> : <ChevronRight />}
                {children.length} 个子任务
              </button>
            )}
            <button type="button" onClick={() => inspect(id)}>
              <Wrench />
              查看调用
            </button>
            {available.has(id) && (
              <button type="button" onClick={() => target(id)}>
                <MessagesSquare />
                选择此成员
              </button>
            )}
          </div>
        </div>
        {expanded && !!children.length && <ol>{children.map(branch)}</ol>}
      </li>
    )
  }

  return (
    <>
      <div className="inspect-filters">
        <label>
          <Search />
          <input
            type="search"
            placeholder="搜索角色或编号"
            aria-label="搜索角色或编号"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </label>
        {!searching && collapsed.size > 0 && (
          <button onClick={() => setCollapsed(new Set())}>全部展开</button>
        )}
      </div>
      <div className="records tree-canvas">
        {roots.length ? (
          <ol className="agent-tree" aria-label="Agent 拓扑图">
            {roots.map(branch)}
          </ol>
        ) : (
          <p className="inspect-note">没有匹配的成员</p>
        )}
      </div>
    </>
  )
}
