import { dataSymbol, useData } from "vitepress";
import DefaultTheme from "vitepress/theme";
import { computed, h, provide } from "vue";
import "./custom.css";

const translations = new Set(Object.keys(import.meta.glob("../../zh/**/*.md")));

export default {
  extends: DefaultTheme,
  Layout: {
    setup() {
      const data = useData();
      // Link to the Chinese home page when a reference page has no translation.
      const theme = computed(() =>
        data.localeIndex.value === "root" &&
        !translations.has(`../../zh/${data.page.value.relativePath}`)
          ? { ...data.theme.value, i18nRouting: false }
          : data.theme.value
      );
      provide(dataSymbol, { ...data, theme });
      return () => h(DefaultTheme.Layout);
    },
  },
};
