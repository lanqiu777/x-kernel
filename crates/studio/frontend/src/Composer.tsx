import { ArrowUp, Box, CircleStop, Pause, Play, RotateCcw } from 'lucide-react'
import { useLayoutEffect, type ReactNode, type RefObject } from 'react'
import { labels, recipients, type Command, type Detail } from './domain'

type Props = {
  binding: ReactNode
  grants: ReactNode
  model: string
  detail?: Detail
  target: number
  setTarget: (id: number) => void
  input: RefObject<HTMLTextAreaElement | null>
  text: string
  edit: (s: string) => void
  disabled: boolean
  pending: boolean
  run: (command: Command) => void
  create: () => void
}
export function Composer({
  model,
  binding,
  grants,
  detail,
  target,
  setTarget,
  input,
  text,
  edit,
  disabled,
  pending,
  run,
  create,
}: Props) {
  const status = detail?.status
  const agents = recipients(detail)
  const agent = agents.find((a) => a.id === target) ?? agents[0]
  const visible = !detail || status === 'done' || !!agent
  useLayoutEffect(() => {
    const el = input.current
    if (el) {
      el.style.height = '0px'
      el.style.height = el.scrollHeight + 'px'
    }
  }, [text, visible, input])
  const send = () => {
    if (!disabled && text.trim()) run({ action: 'send', agent: agent?.id ?? 1, text: text.trim() })
  }
  return (
    <div className="controls">
      {agent && (
        <div className="actions">
          <select
            value={agent.id}
            aria-label="消息接收者"
            disabled={pending}
            onChange={(e) => setTarget(Number(e.target.value))}
          >
            {agents.map((a) => (
              <option key={a.id} value={a.id}>
                {a.role} #{a.id} · {a.paused ? '已暂停' : labels[a.status]}
              </option>
            ))}
          </select>
          <button
            disabled={disabled}
            onClick={() => run({ action: agent.paused ? 'resume' : 'pause', agent: agent.id })}
          >
            {agent.paused ? (
              <>
                <Play />
                继续
              </>
            ) : (
              <>
                <Pause />
                暂停
              </>
            )}
          </button>
          <button
            disabled={disabled}
            onClick={() => {
              if (confirm('确认取消 Agent #' + agent.id + ' 及其子任务？'))
                run({ action: 'cancel', agent: agent.id })
            }}
          >
            <CircleStop />
            取消
          </button>
        </div>
      )}
      {visible ? (
        <form
          className="composer"
          onSubmit={(e) => {
            e.preventDefault()
            send()
          }}
        >
          <textarea
            ref={input}
            rows={1}
            value={text}
            aria-label="输入消息"
            onChange={(e) => edit(e.target.value)}
            readOnly={pending}
            placeholder={
              !detail ? '输入任务或问题…' : status === 'done' ? '继续追问…' : '为所选 Agent 补充信息…'
            }
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing && e.keyCode !== 229) {
                e.preventDefault()
                send()
              }
            }}
          />
          <div className="tools">
            {detail ? (
              <span title={model}>
                <Box />
                {model}
              </span>
            ) : (
              binding
            )}
            <small>Shift + Enter 换行</small>
            <button type="submit" disabled={disabled || !text.trim()} aria-label="发送">
              <ArrowUp />
            </button>
          </div>
          {!detail && grants}
        </form>
      ) : status === 'offline' ? (
        <button className="primary" disabled={disabled} onClick={() => run({ action: 'restore' })}>
          <RotateCcw />
          恢复会话
        </button>
      ) : (
        <button className="primary" onClick={create} disabled={pending}>
          新建会话
        </button>
      )}
    </div>
  )
}
