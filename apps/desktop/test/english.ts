import { i18n } from '@lingui/core'

// Tests read the English texts as they are in the code, without a catalog.
i18n.loadAndActivate({ locale: 'en', locales: 'en-US', messages: {} })
