import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { App } from './App'
import './style.css'
import './reading.css'
import './workbench.css'
import './observability.css'

const client = new QueryClient({
  defaultOptions: {
    queries: { retry: false, gcTime: 60_000 },
    mutations: { retry: false, networkMode: 'always' },
  },
})
createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <QueryClientProvider client={client}>
      <App />
    </QueryClientProvider>
  </StrictMode>,
)
