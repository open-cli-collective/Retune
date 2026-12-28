/** The Lingui plugin of Vite compiles catalogs when they are imported. */
declare module '*.po' {
  export const messages: import('@lingui/core').Messages
}
