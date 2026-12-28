import { recentCalls, type ModelCall } from './modelTrace'
import { ReasoningPreview } from './ReasoningPreview'
import { useEffect, useRef } from 'react'
import { Article, CopyButton } from './Article'
import { Mark } from './Sidebar'
import { terminal, type Detail } from './domain'
import { useLive } from './live'
import { GitFork, Radio } from 'lucide-react'

export function Conversation({
  detail,
  calls,
  branch,
  busy,
}: {
  calls?: ModelCall[]
  detail: Detail
  branch: (answer: number) => void
  busy: boolean
}) {
  const active = !terminal(detail.status) && detail.status !== 'offline'
  const live = useLive(detail.id, active)
  const latest = !active && calls && recentCalls(calls, 1)[0]

  let answers = 0
  const rows = detail.messages.map((message) => ({
    ...message,
    answer: message.role === 'assistant' ? ++answers : 0,
  }))
  const feed = useRef<HTMLDivElement>(null)
  const pinned = useRef(true)
  useEffect(() => {
    const node = feed.current!
    if (pinned.current) node.scrollTop = node.scrollHeight
  }, [detail.messages, live.text, live.summary, latest && latest.summary])
  return (
    <div
      className="feed"
      ref={feed}
      onScroll={({ currentTarget: node }) => {
        pinned.current = node.scrollHeight - node.scrollTop - node.clientHeight < 80
      }}
    >
      <div role="log" aria-label="消息" className="thread">
        {rows.map(({ role, text, answer }, index) => (
          <article key={index} className={role}>
            {role === 'user' ? (
              <p>{text}</p>
            ) : (
              <>
                <div className="author">
                  <Mark /> x-kernel
                </div>
                <Article text={text} />
                <div className="answer-actions">
                  <CopyButton read={() => text} />
                  {detail.fork_points?.includes(answer) && (
                    <button
                      className="fork"
                      disabled={busy}
                      aria-label={'从回答 ' + answer + ' 创建分支'}
                      onClick={() => branch(answer)}
                    >
                      <GitFork />
                      从这里分支
                    </button>
                  )}
                </div>
              </>
            )}
          </article>
        ))}
        {latest && latest.summary && (
          <ReasoningPreview
            text={latest.summary}
            caption={'主 Agent · 回合 ' + (latest.turn + 1) + ' / 轮次 ' + (latest.round + 1)}
          />
        )}
        {active && live.summary && (
          <ReasoningPreview text={live.summary} caption="主 Agent · 实时预览" />
        )}
        {active && live.text && (
          <div>
            <div className="preview-title">
              <Radio />
              实时预览{live.clipped ? ' · 预览已达上限，等待完整回答' : ''}
            </div>
            <div className="preview">{live.text}</div>
          </div>
        )}
        {active && live.retrying && <p className="working">正在重连预览，仍会刷新已保存的消息。</p>}
        {detail.status === 'running' && !live.text && !live.retrying && !live.summary && (
          <p className="working" role="status">
            <i />
            正在处理任务…
          </p>
        )}
        {detail.error && (
          <div className="warning" role="alert">
            {detail.error}
          </div>
        )}
      </div>
    </div>
  )
}
