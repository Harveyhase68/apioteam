import { expect, test } from "vitest";
import type { Field } from "../api";
import { joinUrl, splitUrl } from "./url";

const field = (name: string, value: string | null, enabled = true): Field => ({ name, value, enabled });

test.each([
  "https://a.test/x?q=1&q=2&flag&empty=#part",
  "https://a.test/?",
  "{{base}}/a b?x=ä%20+=&&y",
  "https://a.test/?a=b=c?d",
  "a#b?c=d",
])("typing keeps %s as it is", (text) => {
  const { url, query } = splitUrl(text, []);
  expect(joinUrl(url, query)).toBe(text);
});

test("table values cannot break out of their parameter", () => {
  const text = joinUrl("https://a.test", [field("a=b", "1&c=2#x")]);
  expect(text).toBe("https://a.test?a%3Db=1%26c=2%23x");
  expect(splitUrl(text, []).query).toHaveLength(1);
});

test("editing the URL keeps disabled parameters and descriptions", () => {
  const before = [{ ...field("a", "1"), description: "first" }, field("off", "x", false), field("b", "2")];
  expect(joinUrl("u", before)).toBe("u?a=1&b=2");
  expect(splitUrl("u?a=9&b=2&c", before).query).toEqual([
    { ...field("a", "9"), description: "first" },
    field("off", "x", false),
    field("b", "2"),
    field("c", null),
  ]);
  expect(splitUrl("u", before).query).toEqual([field("off", "x", false)]);
});
