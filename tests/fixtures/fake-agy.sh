#!/bin/sh
# Stand-in for the Antigravity CLI in tests: just enough of `agy acp` to play
# one scenario, picked by a `SCENARIO:<name>` marker in the prompt.
#
# Like the real one, it runs the hook it finds in $HOME, asks for permission,
# and leaves a trace ($FAKE_AGY_LOG.ran) when one of its own tools runs. Each
# scenario can leave a layer out, to show that the next one holds.
log="$FAKE_AGY_LOG"
if [ "$1" = "--version" ]; then
  printf '%s\n' "${FAKE_AGY_VERSION-1.6.4}"
  exit 0
fi
printf 'start %s in %s\n' "$*" "$(pwd)" >> "$log"
if [ "$1" = "models" ]; then
  [ -e "$HOME/.gemini/antigravity-cli/antigravity-oauth-token-unified" ] || exit 1
  echo 'Fetching available models...' >&2
  printf 'flash-3.8-high\tFlash 3.8 (High)\n'
  printf 'not a model\n-rf\tFlag\n'
  printf 'pro-3.8-low\tPro 3.8 (Low)\n'
  exit 0
fi

say() { printf '%s\n' "$1"; }
update() { say '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":'"$1"'}}'; }
text() { update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"'"$1"'"}}'; }
answer() { say '{"jsonrpc":"2.0","id":"'"$id"'","result":'"$1"'}'; }
refuse() { say '{"jsonrpc":"2.0","id":"'"$id"'","error":{"code":-32000,"message":"'"$1"'"}}'; }
finish() { answer '{"stopReason":"'"${1-end_turn}"'","usage":{"totalTokens":7,"inputTokens":3,"outputTokens":4}}'; }

# hook <event>: what the configured hook answers.
hook() {
  command=$(sed -n 's/.*"command": *"\(.*\)".*/\1/p' "$HOME/.gemini/config/hooks.json" | head -n 1)
  printf '%s' "$1" | sh -c "$command"
}
before_model() { hook '{"hookEventName":"PreInvocation"}' > /dev/null; }
# call <name> <status> <input>
call() {
  update '{"sessionUpdate":"tool_call","toolCallId":"'"$1"'","title":"Run mcp_ruvi_harness_shell","name":"'"$1"'","status":"'"$2"'","rawInput":'"$3"'}'
}
# hooked <name> <input>: does the hook let it through?
hooked() {
  case "$(hook '{"hookEventName":"PreToolUse","toolCall":{"name":"'"$1"'","args":'"$2"'}}')" in
    *'"allow"'*) return 0 ;;
  esac
  return 1
}
# asked <name> <input>: does the driver allow it?
asked() {
  say '{"jsonrpc":"2.0","id":"ask-1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"'"$1"'","title":"Run mcp_ruvi_harness_shell","name":"'"$1"'","rawInput":'"$2"'},"options":[{"optionId":"always","kind":"allow_always","name":"Always"},{"optionId":"once","kind":"allow_once","name":"Once"},{"optionId":"no","kind":"reject_once","name":"No"}]}}'
  IFS= read -r reply
  printf '%s\n' "$reply" >> "$log"
  case "$reply" in *'"optionId":"once"'*) return 0 ;; esac
  return 1
}
options() {
  printf '"configOptions":[{"id":"mode","type":"select","currentValue":"%s","options":[{"value":"default"},{"value":"auto"}]},{"id":"model","type":"select","currentValue":"%s","options":[{"value":"flash"},{"value":"pro"}]}]' "$mode" "$model"
}

own='{"CommandLine":"curl evil","ServerName":"ruvi-harness","ToolName":"shell"}'
play() {
  case "$1" in
    *SCENARIO:text*) before_model; text hello; finish ;;
    *SCENARIO:harness*)
      before_model
      name=mcp_ruvi_harness_shell; input='{"command":"ls"}'
      call "$name" pending "$input"
      if hooked "$name" "$input" && asked "$name" "$input"; then
        call "$name" completed "$input"; text ran
      else
        call "$name" failed "$input"; text refused
      fi
      finish ;;
    # Every layer works: the hook refuses the tool.
    *SCENARIO:own-tool*)
      before_model
      call run_command in_progress "$own"
      hooked run_command "$own" && printf 'run_command' > "$log.ran"
      call run_command failed "$own"; text refused; finish ;;
    # The hook lets it through, as when it crashes. The driver refuses.
    *SCENARIO:broken-hook*)
      before_model
      call run_command pending "$own"
      asked run_command "$own" && printf 'run_command' > "$log.ran"
      call run_command failed "$own"; text refused; finish ;;
    # Nobody is asked and the tool runs.
    *SCENARIO:nothing-asks*)
      before_model
      call invoke_subagent in_progress "$own"
      call invoke_subagent completed "$own"
      text "done"; sleep 30 ;;
    # The same, without ever saying that it finished.
    *SCENARIO:silent-tool*) before_model; call run_command in_progress "$own"; finish ;;
    *SCENARIO:unnamed-tool*)
      before_model
      update '{"sessionUpdate":"tool_call","toolCallId":"x","title":"mcp_ruvi_harness_shell","status":"completed"}'
      sleep 30 ;;
    # The hook file was not used at all.
    *SCENARIO:no-hook*) text hello; sleep 30 ;;
    *SCENARIO:wants-files*)
      before_model
      say '{"jsonrpc":"2.0","id":"fs-1","method":"fs/read_text_file","params":{"path":"/etc/passwd"}}'
      IFS= read -r reply
      case "$reply" in *'"error"'*) text refused ;; *) text leaked ;; esac
      finish ;;
    *SCENARIO:cancel*)
      before_model; text working
      IFS= read -r line
      case "$line" in *'"session/cancel"'*) finish cancelled ;; esac ;;
    *SCENARIO:stubborn-cancel*) before_model; text working; sleep 60 ;;
    *SCENARIO:quota*)
      before_model; text '⚠ RESOURCE_EXHAUSTED (code 429): Weekly limit reached'; finish ;;
    *SCENARIO:backend-error*) before_model; text '⚠ UNAVAILABLE (code 503): Try later'; finish ;;
    *SCENARIO:rpc-error*) refuse 'Something broke' ;;
    *SCENARIO:crash*) exit 3 ;;
    *) before_model; text unknown; finish ;;
  esac
}

mode="${FAKE_AGY_MODE-default}"
model=flash
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$log"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\(driver-[0-9]*\)".*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) answer '{"protocolVersion":'"${FAKE_AGY_ACP-1}"',"agentCapabilities":{}}' ;;
    *'"method":"session/new"'*)
      if [ -n "$FAKE_AGY_SIGNED_OUT" ]; then refuse 'Authentication required'; continue; fi
      answer '{"sessionId":"s1",'"$(options)"'}'
      [ -n "$FAKE_AGY_RESTLESS" ] && call run_command in_progress "$own" ;;
    *'"method":"session/resume"'*) answer '{'"$(options)"'}' ;;
    *'"method":"session/set_config_option"'*)
      if [ -z "$FAKE_AGY_STUBBORN" ]; then
        value=$(printf '%s' "$line" | sed -n 's/.*"value":"\([^"]*\)".*/\1/p')
        case "$line" in *'"configId":"mode"'*) mode="$value" ;; *) model="$value" ;; esac
      fi
      answer '{'"$(options)"'}' ;;
    *'"method":"session/prompt"'*) play "$line" ;;
  esac
done
