import { useEffect, useRef, useState, type ReactNode } from 'react'
import { Activity, Network, Wrench, X } from 'lucide-react'
import type { Detail, ToolSpan, Trace } from './domain'
import { AgentTree } from './AgentTree'
import { ToolTimeline } from './ToolTimeline'
import './inspection.css'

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

export type Panel = 'agents' | 'trace' | 'tools'
type Props = {
  detail: Detail
  panel: Panel
  change: (p: Panel) => void
  target: (id: number) => void
  tools?: ToolSpan[]
  toolsError?: Error | null
  events?: Trace[]
  error?: Error | null
  close: () => void
}

export function Inspector({
  detail,
  panel,
  change,
  target,
  tools,
  toolsError,
  events,
  error,
  close,
}: Props) {
  const [selected, select] = useState<number | null>(null)
  return (
    <section className="inspector">
      <header className="between">
        <button aria-pressed={panel === 'agents'} onClick={() => change('agents')}>
          <Network />
          Agent
        </button>
        <button aria-pressed={panel === 'tools'} onClick={() => change('tools')}>
          <Wrench />
          工具调用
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
      {panel === 'agents' && (
        <AgentTree
          detail={detail}
          target={target}
          inspect={(id) => {
            select(id)
            change('tools')
          }}
        />
      )}
      {panel === 'tools' &&
        (toolsError ? (
          <p className="inspect-note" role="alert">
            {toolsError.message}
          </p>
        ) : !tools ? (
          <p className="inspect-note">正在加载…</p>
        ) : (
          <ToolTimeline agents={detail.agents} selected={selected} select={select} calls={tools} />
        ))}
      {panel === 'trace' && (
        <div className="records">
          {error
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
                        {e.agent ? ' · Agent #' + e.agent + ' · 第 ' + (e.turn + 1) + ' 回合' : ''}
                      </small>
                    </div>
                  ))}
        </div>
      )}
    </section>
  )
}
