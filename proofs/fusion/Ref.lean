import Fusion

open Fusion

def readSource (path : String) : IO Source := do
  let bytes ← IO.FS.readBinFile path
  return (path, bytes.toList)

def render (row : Row Unit (List Byte)) : ByteArray :=
  row.file.toUTF8 ++ "\t".toUTF8 ++ (toString row.line).toUTF8 ++ "\t".toUTF8
    ++ ⟨row.text.toArray⟩ ++ "\n".toUTF8

def main (args : List String) : IO UInt32 := do
  match args with
  | verb :: count :: files =>
    let sources ← files.mapM readSource
    let rows := catRows (fun _ => ()) (asLines sources)
    let n := count.toNat!
    let window :=
      match verb with
      | "first" => first n rows
      | "last" => last n rows
      | _ => skip n rows
    let stdout ← IO.getStdout
    for row in window do
      stdout.write (render row)
    return 0
  | _ => return 2
