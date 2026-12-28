import { useEffect } from 'react'
import { completePrefix, prepareCompletion } from './ui.ts'

export function AutocompleteInput({ suggestions, value, onValue, placeholder, disabled, ariaLabel, onBlur, onKeyDown }: {
  suggestions: string[]
  value: string
  onValue: (value: string) => void
  placeholder?: string
  disabled?: boolean
  ariaLabel?: string
  onBlur?: React.FocusEventHandler<HTMLInputElement>
  onKeyDown?: React.KeyboardEventHandler<HTMLInputElement>
}) {
  useEffect(() => prepareCompletion(suggestions), [suggestions])
  return <input aria-label={ariaLabel} disabled={disabled} value={value} placeholder={placeholder} onBlur={onBlur} onKeyDown={onKeyDown} onChange={(event) => {
    const input = event.target
    const typed = input.value
    const insertion = (event.nativeEvent as InputEvent).inputType === 'insertText' && input.selectionStart === typed.length
    const suggestion = insertion && completePrefix(suggestions, typed)
    if (suggestion) {
      input.value = suggestion
      input.setSelectionRange(typed.length, suggestion.length)
    }
    onValue(suggestion || typed)
  }} />
}
