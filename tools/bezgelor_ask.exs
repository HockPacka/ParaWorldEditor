# Asks the Bezgelor node the editor started (tools/bezgelor_server.py): `<node> ping`, or `<node> stop` for a
# clean end. `rc4` tells whether this Erlang can do the cipher the game's login needs, `<node> rc4` whether that node can.
# RC4 with the key "Key" turns "Plaintext" into BBF316E8D940AF0AD3.
defmodule Ask do
  def rc4(run) do
    state = run.(:crypto_init, [:rc4, "Key", "", true])
    if run.(:crypto_update, [state, "Plaintext"]) == Base.decode16!("BBF316E8D940AF0AD3"), do: IO.puts("rc4: ok")
  rescue
    _ -> :no
  end
end

case System.argv() do
  ["rc4"] ->
    Ask.rc4(&apply(:crypto, &1, &2))

  [name, what] ->
    node = String.to_atom(name)
    if Node.connect(node) != true, do: System.halt(1)
    if what == "stop", do: :rpc.call(node, System, :stop, [0])
    if what == "rc4" and :rpc.call(node, :crypto, :supports, [:ciphers]) |> Enum.member?(:rc4), do: IO.puts("rc4: ok")
end

System.halt(0)
