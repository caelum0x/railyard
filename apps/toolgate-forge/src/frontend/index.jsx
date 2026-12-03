// UI Kit frontend for the jira:issuePanel module (render: native). Forge's
// own build pipeline bundles this file from the `resources` entry in
// manifest.yml — no manual webpack/vite step for the app author.
import React, { useEffect, useState } from 'react';
import ForgeReconciler, {
  Box,
  Text,
  Button,
  Select,
  Textfield,
  Stack,
  Inline,
  Spinner,
  SectionMessage,
  useProductContext,
} from '@forge/react';
import { invoke } from '@forge/bridge';

// Real tool ids from Toolgate's live public catalog (apps/toolgate/catalog/
// tools/public.yaml): web.read.readable extracts a page's main text as
// markdown; company.lei.lookup resolves a legal entity name to its real
// GLEIF LEI record. Both are free, keyless and idempotent.
const TOOL_OPTIONS = [
  {
    label: 'Fetch a URL as readable text (web.read.readable)',
    value: 'web.read.readable',
    buildInput: (ctx, text) => ({ url: text || ctx.url || '' }),
    placeholder: 'https://example.com',
  },
  {
    label: 'Look up a company by legal name (company.lei.lookup)',
    value: 'company.lei.lookup',
    buildInput: (ctx, text) => ({ name: text || ctx.summary || '' }),
    placeholder: 'Acme Inc.',
  },
];

const App = () => {
  const context = useProductContext();
  const issueKey = context?.extension?.issue?.key;

  const [issueCtx, setIssueCtx] = useState(null);
  const [toolValue, setToolValue] = useState(TOOL_OPTIONS[0].value);
  const [inputText, setInputText] = useState('');
  const [status, setStatus] = useState('idle'); // idle | loading | running | done | error
  const [error, setError] = useState(null);
  const [lastResult, setLastResult] = useState(null);

  useEffect(() => {
    if (!issueKey) return;
    setStatus('loading');
    invoke('getIssueContext', { issueKey })
      .then((ctx) => {
        setIssueCtx(ctx);
        setInputText(ctx.url || '');
        setStatus('idle');
      })
      .catch((e) => {
        setError(e.message || String(e));
        setStatus('error');
      });
  }, [issueKey]);

  const selectedTool = TOOL_OPTIONS.find((t) => t.value === toolValue) || TOOL_OPTIONS[0];

  const run = async () => {
    if (!issueKey) return;
    setStatus('running');
    setError(null);
    try {
      const input = selectedTool.buildInput(issueCtx || {}, inputText);
      const { result } = await invoke('runToolAndComment', {
        issueKey,
        toolId: selectedTool.value,
        input,
      });
      setLastResult(result);
      setStatus('done');
    } catch (e) {
      setError(e.message || String(e));
      setStatus('error');
    }
  };

  return (
    <Box padding="space.100">
      <Stack space="space.100">
        <Text weight="bold">Toolgate</Text>
        <Text size="small">
          Pull real external context into this issue through Scribase Toolgate's live tool
          catalog (toolgate.scribase.com), and post the real result as a comment.
        </Text>

        {status === 'loading' && <Spinner size="small" />}

        <Select
          label="Tool"
          options={TOOL_OPTIONS.map((t) => ({ label: t.label, value: t.value }))}
          value={{ label: selectedTool.label, value: selectedTool.value }}
          onChange={(opt) => setToolValue(opt.value)}
        />

        <Textfield
          placeholder={selectedTool.placeholder}
          value={inputText}
          onChange={(e) => setInputText(e.target.value)}
        />

        <Inline space="space.100">
          <Button appearance="primary" onClick={run} isDisabled={status === 'running' || !issueKey}>
            {status === 'running' ? 'Running…' : 'Run tool & post comment'}
          </Button>
        </Inline>

        {status === 'error' && error && (
          <SectionMessage appearance="error" title="Toolgate call failed">
            <Text>{error}</Text>
          </SectionMessage>
        )}

        {status === 'done' && lastResult && (
          <SectionMessage appearance="success" title="Posted to this issue">
            <Text size="small">
              Provider: {lastResult.meta?.provider || 'unknown'} · Cost:{' '}
              {lastResult.meta?.cost_micros ?? 0} µ$
            </Text>
          </SectionMessage>
        )}
      </Stack>
    </Box>
  );
};

ForgeReconciler.render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
