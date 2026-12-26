import { useEffect, useRef, type ReactNode } from 'react'
import { Activity, Network, X } from 'lucide-react'
import { labels, recipients, type Detail, type Trace } from './domain'

export function Modal({
  children,
  close,
  name,
}: {
  children: ReactNode
  close: () => void
  name: string
}) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    const dialog = ref.current!
    dialog.showModal()
    return () => dialog.close()
  }, [])
  return (
    <dialog
      aria-label={name}
      ref={ref}
      onCancel={close}
      onClick={(e) => {
        if (e.target === e.currentTarget) close()
      }}
    >
      {children}
    </dialog>
  )
}

export type Panel = 'agents' | 'trace'
type Props = {
  detail: Detail
  panel: Panel
  change: (p: Panel) => void
  target: (id: number) => void
  events?: Trace[]
  error?: Error | null
  close: () => void
}

export function Inspector({ detail, panel, change, target, events, error, close }: Props) {
  const available = recipients(detail)
  return (
    <section className="inspector">
      <header className="between">
        <button aria-pressed={panel === 'agents'} onClick={() => change('agents')}>
          <Network />
          Agent
        </button>
        <button aria-pressed={panel === 'trace'} onClick={() => change('trace')}>
          <Activity />
          运行事件
        </button>
        <button className="icon" onClick={close} aria-label="关闭面板">
          <X />
        </button>
      </header>
      <div className="stats">
        {detail.agents.length} 个成员 · {detail.tokens.toLocaleString()} tokens
      </div>
      <div className="records">
        {panel === 'agents'
          ? detail.agents.map((a) => (
              <div className="record" key={a.id}>
                <div className="between">
                  <strong>
                    {a.role} #{a.id}
                  </strong>
                  <span>{a.paused ? '已暂停' : labels[a.status]}</span>
                </div>
                <small>
                  {a.parent ? '上级 #' + a.parent : '主 Agent'} · 已执行 {a.turns} 回合
                </small>
                {available.some((t) => t.id === a.id) && (
                  <button onClick={() => target(a.id)}>选择此成员</button>
                )}
              </div>
            ))
          : error
            ? error.message
            : !events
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
                        {e.agent ? ' · Agent #' + e.agent + ' · 第 ' + e.turn + ' 回合' : ''}
                      </small>
                    </div>
                  ))}
      </div>
    </section>
  )
}
