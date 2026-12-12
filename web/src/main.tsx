import { createRoot } from 'react-dom/client'
import { Component, type ReactNode } from 'react'
import './shared/base.css'
import { App } from './app/App'
import { report } from './app/store'

class Boundary extends Component<{ children: ReactNode }> {
  state = { failed: false }
  static getDerivedStateFromError() {
    return { failed: true }
  }
  render() {
    return this.state.failed ? (
      <div className="splash">
        <div className="stack">
          <h2>Не удалось открыть интерфейс</h2>
          <button className="btn" onClick={() => location.reload()}>
            Перезагрузить
          </button>
        </div>
      </div>
    ) : (
      this.props.children
    )
  }
}
window.addEventListener('unhandledrejection', (e) => report(e.reason))
createRoot(document.getElementById('root')!).render(
  <Boundary>
    <App />
  </Boundary>,
)
