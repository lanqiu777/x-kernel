import { ShieldCheck, X } from 'lucide-react'
import { useState } from 'react'
import { useQuery, useMutation } from '@tanstack/react-query'
import { request } from './api'
import { Modal } from './Inspector'
import './review.css'

const names = { text_read: '读取文本', text_write: '写入文本', run_command: '执行命令' }
type Tool = keyof typeof names
type Item = {
  id: string
  remaining_ms: number
  preview: {
    tool: Tool
    path: string
    before: string | null
    after: string | null
    command: string | null
    argv: string[] | null
    custom: boolean
  }
}
const outcomes: Record<string, string> = {
  denied: '已拒绝',
  expired: '已过期',
  interrupted: '中断',
  cancelled: '已取消',
  failed: '执行失败',
  completed: '已批准并完成',
}
type Data = { pending: Item[]; events: { id: string; tool: Tool; result: string; at: number }[] }

function Source({ title, body }: { title: string; body: string }) {
  return (
    <section>
      <h4>
        {title} · {new TextEncoder().encode(body).byteLength} 字节
      </h4>
      <pre>{body || '（空文件）'}</pre>
      <details>
        <summary>核对转义字符</summary>
        <pre>{JSON.stringify(body)}</pre>
      </details>
    </section>
  )
}

export function ReviewBar({ id, active }: { id: string; active: boolean }) {
  const [open, show] = useState<string | null>(null)
  const path = 'sessions/' + encodeURIComponent(id) + '/approvals'
  const queue = useQuery({
    queryKey: ['approvals', id, active],
    queryFn: ({ signal }) => request<Data>(path, signal),
    refetchInterval: active ? 1000 : false,
    gcTime: 0,
  })
  const vote = useMutation({
    mutationFn: ({ ticket, allow }: { ticket: string; allow: boolean }) =>
      request(path + '/' + encodeURIComponent(ticket), undefined, { allow }),
    onSuccess: () => show(null),
    onSettled: () => void queue.refetch(),
  })
  const next = queue.data?.pending[0]
  const detail = queue.data?.pending.find((item) => item.id === open)
  const recent = queue.data?.events || []
  const close = () => show(null)
  const preview = detail?.preview
  const expired = !!open && !preview && open !== 'history'
  return (
    <>
      <div className={'review-bar' + (next ? ' needed' : '')} role="status">
        <ShieldCheck />
        <strong>{next ? names[next.preview.tool] + ' 待审批' : '逐次审批'}</strong>
        {queue.error ? (
          <button onClick={() => void queue.refetch()}>刷新审批队列</button>
        ) : next ? (
          <>
            <span>{Math.ceil(next.remaining_ms / 1000)} 秒</span>
            <button
              onClick={() => {
                vote.reset()
                show(next.id)
              }}
            >
              查看请求
            </button>
          </>
        ) : (
          <button onClick={() => show('history')}>
            {recent.length ? outcomes[recent[0].result] + ' · ' : ''}审批记录
          </button>
        )}
      </div>
      {open && (
        <Modal name="操作审批" close={close}>
          <div className="review-card">
            <header>
              <ShieldCheck />
              <h3>{preview ? names[preview.tool] : '审批记录'}</h3>
              <button aria-label="关闭审批" onClick={close}>
                <X />
              </button>
            </header>
            <div className="review-scroll">
              {expired && <p>该请求已处理或失效。</p>}
              {detail && preview ? (
                <>
                  <p>主 Agent · 剩余 {Math.ceil(detail.remaining_ms / 1000)} 秒</p>
                  <h4>授权目录下的相对路径</h4>
                  <code>{JSON.stringify(preview.path)}</code>
                  {preview.command && (
                    <>
                      <h4>命令 · 从标准输入读取下方快照</h4>
                      <code>
                        {preview.command} · {JSON.stringify(preview.argv)}
                      </code>
                      {preview.custom && (
                        <p className="review-risk">
                          自定义程序使用当前用户权限运行，可能联网或读写授权目录外的文件。请核对程序及全部参数，确认可信后再批准。
                        </p>
                      )}
                    </>
                  )}
                  <p className="review-risk">
                    {preview.tool === 'text_write'
                      ? preview.before === null
                        ? '将创建新文件。'
                        : '将替换整个文件，请核对修改前后的内容。'
                      : '批准后将把读取内容或命令输出发送给模型，并保存在本地会话中。请检查敏感信息。'}
                  </p>
                  {preview.before !== null && (
                    <Source title={preview.after === null ? '输入快照' : '原文'} body={preview.before} />
                  )}
                  {preview.after !== null && <Source title="将写入" body={preview.after} />}
                </>
              ) : (
                <>
                  <p>本次进程保留最近 128 项，以下仅显示当前会话最近 12 项。</p>
                  {!recent.length && <p>暂无审批记录。</p>}
                  {recent.map((event) => (
                    <p key={event.id}>
                      {new Date(event.at * 1000).toLocaleTimeString()} · {names[event.tool]} ·{' '}
                      {outcomes[event.result]}
                    </p>
                  ))}
                </>
              )}
              {vote.error && <p role="alert">{vote.error.message}</p>}
            </div>
            {detail && (
              <footer>
                <button
                  disabled={vote.isPending}
                  onClick={() => vote.mutate({ ticket: detail.id, allow: false })}
                >
                  拒绝
                </button>
                <button
                  className="primary"
                  disabled={vote.isPending || !!queue.error}
                  onClick={() => vote.mutate({ ticket: detail.id, allow: true })}
                >
                  仅允许本次
                </button>
              </footer>
            )}
          </div>
        </Modal>
      )}
    </>
  )
}
