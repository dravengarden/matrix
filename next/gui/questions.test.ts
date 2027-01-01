import { test, expect } from "bun:test";
import { questionFields } from "./questions.ts";
import forms from "./fixture/forms.json";

test("the recorded secret request exposes only a reason and its decline action", () => {
  const request = forms.find((f) => f.name === "secret")?.request;
  if (request == null) throw new Error("missing form");
  const shown = questionFields(request.tool_call, request.options);
  expect(shown).toEqual({
    tool_call: { title: "Secret input is not supported here.", toolCallId: "item-8" },
    options: request.options.filter((o) => o.optionId === "decline"),
  });
});

test("the existing form can reject overlong free text without clipping the answer", () => {
  const request = forms.find((f) => f.name === "free text")?.request;
  if (request == null) throw new Error("missing form");
  expect(questionFields(request.tool_call, request.options)).toMatchObject({
    tool_call: { _cowboy: { elicitation: { requestedSchema: { properties: { why: { maxLength: 8182 } } } } } },
  });
});
