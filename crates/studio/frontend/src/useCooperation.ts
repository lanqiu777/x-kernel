import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { request } from './api'
import type { Mail } from './cooperation'

type Operation =
  | { kind: 'lead'; lead: string | null }
  | { kind: 'write'; to: string; text: string }
  | { kind: 'review'; mail: string; action: 'accept' | 'dismiss' }

export function useCooperation(id: string) {
  const client = useQueryClient()
  const path = 'sessions/' + encodeURIComponent(id)
  const mail = useQuery({
    queryKey: ['mail', id],
    queryFn: ({ signal }) => request<Mail[]>(path + '/mail', signal),
    refetchInterval: 4000,
  })
  const operation = useMutation({
    mutationFn: (op: Operation) => {
      switch (op.kind) {
        case 'lead':
          return request(path + '/lead', undefined, { lead: op.lead })
        case 'write':
          return request(path + '/mail', undefined, { to: op.to, text: op.text })
        case 'review':
          return request(path + '/mail/' + encodeURIComponent(op.mail), undefined, { action: op.action })
      }
    },
    onSuccess: async (_, op) => {
      const keys = [['sessions'], ['session', id], ['mail']]
      if (op.kind === 'write') keys.push(['session', op.to])
      await Promise.all(keys.map((queryKey) => client.invalidateQueries({ queryKey })))
    },
  })
  return { mail, operation }
}
