import { useEffect, useRef, useId, type ReactNode } from 'react'
import { X } from 'lucide-react'
import { createPortal } from 'react-dom'
import { useStudio } from '@/app/store'
export function Modal({
  title,
  onClose,
  children,
  wide = false,
}: {
  title: string
  onClose: () => void
  children: ReactNode
  wide?: boolean
}) {
  const ref = useRef<HTMLDialogElement>(null)
  const id = useId()
  useEffect(() => {
    const el = ref.current!
    el.showModal()
    return () => el.close()
  }, [])
  return createPortal(
    <dialog
      className={'modal' + (wide ? ' modal-wide' : '')}
      ref={ref}
      aria-labelledby={id}
      onCancel={(e) => {
        e.preventDefault()
        onClose()
      }}
      onClick={(e) => {
        if (e.target === ref.current) onClose()
      }}
    >
      <div className="modal-inner">
        <div className="modal-title">
          <h2 id={id}>{title}</h2>
          <button type="button" className="icon" aria-label="Закрыть" onClick={onClose}>
            <X size={18} />
          </button>
        </div>
        <div className="modal-content">{children}</div>
        <Toast />
      </div>
    </dialog>,
    document.body,
  )
}
export function Toast() {
  const toast = useStudio((s) => s.toast)
  return toast ? (
    <div className={'toast' + (toast.error ? ' error' : '')} role="status">
      {toast.text}
    </div>
  ) : null
}
