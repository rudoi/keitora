import { configDefaults, defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    include: ["scripts/**/*.test.ts"],
    // target/ holds build output, such as the scratch clone the keitora-herdr build script makes.
    exclude: [...configDefaults.exclude, "target/**"],
  },
});
