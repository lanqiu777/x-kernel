import { useState } from 'react'
import {
  ArrowDownLeft,
  ArrowUpRight,
  Check,
  CornerLeftUp,
  CornerDownRight,
  Inbox,
  Network,
  PenLine,
  Quote,
  Send,
  X,
} from 'lucide-react'
import { labels, type Detail, type Summary } from './domain'
import { eligibleLeads, mailStatus, sessionLabel, type Mail } from './cooperation'
import { useCooperation } from './useCooperation'

type Props = {
  current: Detail
  items: Summary[]
  choose: (id: string) => void
  exchange: boolean
  close: () => void
}

type Page = 'lead' | 'mail' | 'write'

export function Cooperation({ current, items, choose, exchange, close }: Props) {
  const { id, pending } = current
  const { mail, operation } = useCooperation(id)
  const [page, show] = useState<Page>(pending ? 'mail' : 'lead')
  const [lead, pickLead] = useState(current.lead || '')
  const [to, pickTarget] = useState(current.lead || '')
  const [body, edit] = useState('')
  const [feedback, notify] = useState('')
  const busy = operation.isPending
  const answer = [...current.messages].reverse().find((m) => m.role === 'assistant')?.text
  const peers = items.filter((s) => s.id !== id)
  const links = peers.filter((s) => s.id === current.lead || s.lead === id)
  const options = (rows: Summary[]) =>
    rows.map((s) => (
      <option value={s.id} key={s.id}>
        {sessionLabel(s)}
      </option>
    ))
  function change(next: Page) {
    operation.reset()
    notify('')
    show(next)
  }
  function entry(message: Mail) {
    const incoming = message.to === id
    const peer = items.find((s) => s.id === (incoming ? message.from : message.to))
    const open = incoming && message.status === 'pending'
    const allowed = ['running', 'waiting', 'paused', 'done'].includes(current.status)
    return (
      <article key={message.id} className="mail-entry">
        <div className="mail-heading">
          {incoming ? <ArrowDownLeft /> : <ArrowUpRight />}
          <button title={peer?.title} disabled={!peer || busy} onClick={() => peer && choose(peer.id)}>
            {peer ? sessionLabel(peer) : '会话不可用'}
          </button>
          <small>{mailStatus[message.status]}</small>
        </div>
        <small>
          {message.origin === 'agent' ? 'Agent' : '用户'} ·{' '}
          {new Date(message.created * 1000).toLocaleString('zh-CN')}
        </small>
        <p>{message.text}</p>
        {message.status === 'uncertain' && <small>请先查看目标会话的历史，避免重复执行。</small>}
        {open && (
          <>
            <small>
              {allowed
                ? '接收后会将正文交给本会话的主 Agent，可能触发工具调用和模型费用。'
                : '当前状态无法接收消息。'}
            </small>
            <div className="review-actions">
              <button
                disabled={busy}
                onClick={() => operation.mutate({ kind: 'review', mail: message.id, action: 'dismiss' })}
              >
                忽略
              </button>
              <button
                className="primary"
                disabled={busy || !allowed}
                onClick={() =>
                  operation.mutate(
                    { kind: 'review', mail: message.id, action: 'accept' },
                    { onSuccess: close },
                  )
                }
              >
                <Check />
                接收并执行
              </button>
            </div>
          </>
        )}
      </article>
    )
  }
  return (
    <section className="cooperation">
      <header className="between">
        <strong>
          <Network />
          会话协作
        </strong>
        <button aria-label="关闭协作" className="icon" onClick={close}>
          <X />
        </button>
      </header>
      <div className="cooperation-title">
        <strong>{sessionLabel(current)}</strong>
        <small>
          {current.model} · {current.workspace === 'default' ? '默认工作区' : current.workspace}
        </small>
      </div>
      <div className="picker">
        <button disabled={busy} aria-pressed={page === 'lead'} onClick={() => change('lead')}>
          <Network />
          协作关系
        </button>
        <button disabled={busy} aria-pressed={page === 'mail'} onClick={() => change('mail')}>
          <Inbox />
          收件箱 {!!pending && <b className="unread">{pending}</b>}
        </button>
        <button disabled={busy} aria-pressed={page === 'write'} onClick={() => change('write')}>
          <PenLine />
          写消息
        </button>
      </div>
      {operation.error && (
        <div className="warning" role="alert">
          {operation.error.message}
        </div>
      )}
      {feedback && (
        <div className="feedback" role="status">
          <Check />
          {feedback}
        </div>
      )}
      <div className="collaboration-page">
        {page === 'lead' && (
          <>
            <label>
              上级会话
              <select
                disabled={busy}
                value={lead}
                onChange={(e) => {
                  pickLead(e.target.value)
                  notify('')
                }}
              >
                <option value="">独立会话</option>
                {options(eligibleLeads(items, id))}
              </select>
            </label>
            <p>
              加入团队后仍保留独立的模型、工作区和历史。
              {exchange
                ? '上下级主 Agent 可通过会话 ID 互寄消息，接收方确认后才会执行。'
                : '你可以手动转交消息，Agent 不会自动交换内容。'}
            </p>
            <button
              disabled={busy || lead === (current.lead || '')}
              className="primary"
              onClick={() =>
                operation.mutate(
                  { kind: 'lead', lead: lead || null },
                  { onSuccess: () => notify(lead ? '协作关系已保存' : '已恢复为独立会话') },
                )
              }
            >
              保存关系
            </button>
            <h3>直属会话</h3>
            {links.length ? (
              links.map((s) => (
                <div className="linked" key={s.id}>
                  <small>
                    {s.id === current.lead ? (
                      <>
                        <CornerLeftUp />
                        上级
                      </>
                    ) : (
                      <>
                        <CornerDownRight />
                        下级
                      </>
                    )}
                  </small>
                  <button title={s.title} disabled={busy} onClick={() => choose(s.id)}>
                    {sessionLabel(s)}
                  </button>
                  <small>{labels[s.status]}</small>
                </div>
              ))
            ) : (
              <p>暂无关联。你可以新建一个会话，再选择它的上级。</p>
            )}
          </>
        )}
        {page === 'mail' && (
          <>
            <p>接收和发出的消息都保留在这里。请先核对来源和正文，再决定是否执行。</p>
            {mail.error ? (
              <div className="warning" role="alert">
                {mail.error.message}
              </div>
            ) : !mail.data ? (
              <p>正在加载…</p>
            ) : mail.data.length ? (
              mail.data.map(entry)
            ) : (
              <div className="empty">
                <Inbox />
                暂无消息
              </div>
            )}
          </>
        )}
        {page === 'write' && (
          <>
            <label>
              接收会话
              <select disabled={busy} value={to} onChange={(e) => pickTarget(e.target.value)}>
                <option value="">{peers.length ? '选择其他会话' : '请先新建另一个会话'}</option>
                {options(peers)}
              </select>
            </label>
            <p>仅转交下方正文。接收方确认前不会打断原任务。</p>
            <label>
              消息内容
              <textarea
                disabled={busy}
                rows={7}
                value={body}
                placeholder="补充背景、结论或需要协助的事项…"
                onChange={(e) => edit(e.target.value)}
              />
            </label>
            <div className="between">
              <button
                disabled={busy || !answer}
                onClick={() => edit(body ? body + '\n\n' + answer : answer || '')}
              >
                <Quote />
                引用最近回答
              </button>
              <button
                disabled={busy || !to || !body.trim()}
                className="primary"
                onClick={() => {
                  operation.mutate(
                    { kind: 'write', to, text: body.trim() },
                    {
                      onSuccess: () => {
                        edit('')
                        show('mail')
                        notify('已发送，等待接收方确认')
                      },
                    },
                  )
                }}
              >
                <Send />
                发送到收件箱
              </button>
            </div>
          </>
        )}
      </div>
    </section>
  )
}
