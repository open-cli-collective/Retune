import type { Messages } from '@lingui/core'
import { messages as english } from './en.po'

type Token = Exclude<Messages[string], string>[number]

const letters = [...'AaCcDdEeGgHhIiJjKkLlNnOoRrSsTtUuWwYyZz']
const accented = [...'ÅàÇçĐďÉéĜĝĤĥÎîĴĵĶķĹĺÑñÔôŔŕŠšŢţÛûŴŵÝýŽž']
const accents = new Map(letters.map((letter, index) => [letter, accented[index]]))

/** Tags such as `<0>` have no letters, so they stay as they are. */
const accent = (text: string) => text.replace(/[a-z]/gi, (letter) => accents.get(letter) ?? letter)

const cases = (token: Token) => typeof token !== 'string' && typeof token[2] === 'object' ? token[2] as Record<string, Token[] | string | number> : undefined
const tokens = (text: Token[] | string | number) => Array.isArray(text) ? text : [String(text)]

function disguise(token: Token): Token {
  if (typeof token === 'string') return accent(token)
  const choices = cases(token)
  // An offset is a number, not a text.
  return choices ? [token[0], token[1], Object.fromEntries(Object.entries(choices)
    .map(([name, text]) => [name, typeof text === 'number' ? text : tokens(text).map(disguise)]))] as Token : token
}

const width = (text: Token[]): number => text.reduce((sum, token) =>
  sum + (typeof token === 'string' ? token.length : Math.max(0, ...Object.values(cases(token) ?? {}).map((choice) => width(tokens(choice))))), 0)

/** `[Šéttîñgš···]`: accents show what is translated, the brackets what is cut off, and the dots make room for longer languages. */
export const pseudo = (text: Token[]): Token[] => ['[', ...text.map(disguise), `${'·'.repeat(Math.ceil(width(text) * 0.4))}]`]

export const messages: Messages = Object.fromEntries(Object.entries(english).map(([id, text]) => [id, pseudo(tokens(text) as Token[])]))
