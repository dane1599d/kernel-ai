# Sourced by run.sh: the log of a batch that does not compile, as newer gh prints
# it, each colour code's escape character written as the two characters ^[.

echo "== batch-ff.sh: rustc errors are read through newer gh's colour codes"
setup
cat "$T/prs/1/sha" > "$T/fail-with"
compile_log kainet/src/tcp.rs:212
e=$'\033'
sed "s/$e/^[/g" "$T/compile.log" > "$T/new.log" && mv "$T/new.log" "$T/compile.log"
ff 1
check "the log holds ^[ and no escape character" 'grep -qF "^[[91m" "$T/compile.log" && ! grep -q "$e" "$T/compile.log"'
check "the error is named, with no colour left" 'grep -qxF "    compile error: kainet/src/tcp.rs:212:14  error[E0609]: no field \`last_use_ms\` on type \`&mut Nap\`" "$T/out"'
