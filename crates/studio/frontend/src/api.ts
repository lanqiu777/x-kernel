import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import type { Command, Detail, Page, Summary, Trace } from './domain'

function credentials() {
  const value = new URLSearchParams(location.hash.slice(1)).get('token')
  if (location.hash) history.replaceState(null, '', location.pathname)
  try {
    if (value) sessionStorage.setItem('studio-token', value)
    return value || sessionStorage.getItem('studio-token')
  } catch {
    return value
  }
}
const token = credentials()

async function request<T>(path: string, signal?: AbortSignal, body?: object): Promise<T> {
  if (!token) throw Error('请从终端打开带有临时令牌的完整链接。')
  const headers = new Headers({ Authorization: 'Bearer ' + token })
  if (body) headers.set('Content-Type', 'application/json')
  const res = await fetch('/api/' + path, {
    method: body ? 'POST' : 'GET',
    headers,
    cache: 'no-store',
    signal,
    body: body && JSON.stringify(body),
    redirect: 'error',
  })
  if (res.status === 401 || res.status === 403) throw Error('请重新打开本次启动的完整链接。')
  if (!res.headers.get('Content-Type')?.includes('application/json')) {
    throw Error('无法读取本地服务响应，请检查 Studio 进程。')
  }
  const data = await res.json()
  if (!res.ok) throw Error(data.error || '请求失败，请稍后再试。')
  return data
}

export function useStudio(id: string, traceOpen: boolean) {
  const client = useQueryClient()
  const path = 'sessions/' + encodeURIComponent(id)
  const list = useQuery({
    queryKey: ['sessions'],
    refetchInterval: 5000,
    queryFn: ({ signal }) => request<{ model: string; sessions: Summary[] }>('sessions', signal),
  })
  const detail = useQuery({
    queryKey: ['session', id],
    enabled: !!id,
    queryFn: ({ signal }) => request<Detail>(path, signal),
    refetchInterval: (query) => (query.state.data?.status === 'running' ? 1000 : 3500),
  })
  const trace = useQuery({
    queryKey: ['trace', id],
    enabled: !!id && traceOpen,
    refetchInterval: 2500,
    queryFn: ({ signal }) => request<Trace[]>(path + '/trace', signal),
  })
  const mutation = useMutation({
    mutationFn: (cmd: Command) => {
      if (!id && cmd.action !== 'send') throw Error('请先选择会话。')
      const body = !id && cmd.action === 'send' ? { text: cmd.text } : cmd
      return request<{ id: string }>(id ? path : 'sessions', undefined, body)
    },
    onSuccess: ({ id }) => {
      for (const key of [['sessions'], ['session', id], ['trace', id]]) {
        void client.invalidateQueries({ queryKey: key })
      }
    },
  })
  return { list, detail, trace, mutation }
}

export function useManual() {
  return useQuery({
    queryKey: ['manual'],
    staleTime: Infinity,
    queryFn: ({ signal }) => request<Page[]>('manual', signal),
  })
}
