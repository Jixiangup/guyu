;; 由扩展 WIT world 生成的最小组件：只用于加载、注册与发布流程的测试。
;; run 存根要么立刻 trap，要么忙等后 trap，都不真正执行业务。
;; 这份文件由 scripts/build-test-fixtures.sh 生成，ABI 变更后重跑，别手改类型编号。
;; fixture: extension-slow-a（run 忙等后 trap）
(component
  (type $ty-guyu:abi/types (;0;)
    (instance
      (type (;0;) (enum "series" "movie"))
      (export (;1;) "media-kind" (type (eq 0)))
      (type (;2;) (enum "animation" "variety"))
      (export (;3;) "category" (type (eq 2)))
      (type (;4;) (option u32))
      (type (;5;) (list 3))
      (type (;6;) (record (field "title" string) (field "episode" 4) (field "season" 4) (field "kind" 1) (field "categories" 5) (field "params" string)))
      (export (;7;) "search-query" (type (eq 6)))
      (type (;8;) (option 1))
      (type (;9;) (record (field "text" string) (field "kind" 8) (field "page" u32) (field "params" string)))
      (export (;10;) "media-query" (type (eq 9)))
      (type (;11;) (record (field "source" string) (field "kind" 1) (field "external-id" string)))
      (export (;12;) "media-ref" (type (eq 11)))
      (type (;13;) (option u64))
      (type (;14;) (list string))
      (type (;15;) (record (field "id" string) (field "title" string) (field "share-url" string) (field "source" string) (field "size" 13) (field "files" 14) (field "meta" string)))
      (export (;16;) "candidate" (type (eq 15)))
      (type (;17;) (list 16))
      (type (;18;) (record (field "query" 7) (field "items" 17)))
      (export (;19;) "candidate-batch" (type (eq 18)))
      (type (;20;) (record (field "query" 7) (field "candidate" 16)))
      (export (;21;) "chosen" (type (eq 20)))
      (type (;22;) (record (field "id" string) (field "name" string) (field "size" 13)))
      (export (;23;) "cloud-file" (type (eq 22)))
      (type (;24;) (record (field "path" string) (field "size" u64)))
      (export (;25;) "downloaded-file" (type (eq 24)))
      (type (;26;) (record (field "source" string) (field "target" string) (field "size" u64)))
      (export (;27;) "published-file" (type (eq 26)))
      (type (;28;) (record (field "library" string) (field "path" string)))
      (export (;29;) "notify-request" (type (eq 28)))
      (type (;30;) (list 23))
      (type (;31;) (list 25))
      (type (;32;) (list 27))
      (type (;33;) (variant (case "query" 7) (case "discover" 10) (case "media" 12) (case "candidates" 19) (case "choice" 21) (case "remote-files" 30) (case "local-files" 31) (case "library-files" 32) (case "notify" 29)))
      (export (;34;) "step-input" (type (eq 33)))
      (type (;35;) (enum "matched" "no-match"))
      (export (;36;) "lookup-status" (type (eq 35)))
      (type (;37;) (option string))
      (type (;38;) (list u32))
      (type (;39;) (record (field "number" u32) (field "episode-count" u32) (field "air-date" 37) (field "aired" 38)))
      (export (;40;) "season-info" (type (eq 39)))
      (type (;41;) (record (field "name" string) (field "role" string) (field "avatar-url" 37)))
      (export (;42;) "cast-member" (type (eq 41)))
      (type (;43;) (list 40))
      (type (;44;) (list 42))
      (type (;45;) (record (field "status" 36) (field "source" string) (field "external-id" string) (field "kind" 1) (field "title" string) (field "original-title" 37) (field "year" 4) (field "overview" 37) (field "poster-url" 37) (field "backdrop-url" 37) (field "seasons" 43) (field "season" u32) (field "latest-aired" 4) (field "aired" 38) (field "categories" 5) (field "director" 37) (field "writers" 37) (field "cast" 44)))
      (export (;46;) "media-info" (type (eq 45)))
      (type (;47;) (list 46))
      (type (;48;) (record (field "items" 47) (field "has-more" bool)))
      (export (;49;) "media-page" (type (eq 48)))
      (type (;50;) (variant (case "candidates" 17) (case "choice" 16) (case "remote-files" 30) (case "local-files" 31) (case "library-files" 32) (case "media" 46) (case "media-list" 49) (case "indexed" bool)))
      (export (;51;) "step-output" (type (eq 50)))
      (type (;52;) (variant (case "done" 51) (case "skip") (case "park") (case "failed" string)))
      (export (;53;) "step-result" (type (eq 52)))
      (type (;54;) (record (field "config-json" string) (field "library-root" 37) (field "staging-dir" 37) (field "episodes" 38)))
      (export (;55;) "call-context" (type (eq 54)))
    )
  )
  (import "guyu:abi/types" (instance $guyu:abi/types (;0;) (type $ty-guyu:abi/types)))
  (type $ty-guyu:abi/kv (;1;)
    (instance
      (type (;0;) (option string))
      (type (;1;) (func (param "k" string) (result 0)))
      (export (;0;) "get" (func (type 1)))
      (type (;2;) (result (error string)))
      (type (;3;) (func (param "k" string) (param "v" string) (result 2)))
      (export (;1;) "set" (func (type 3)))
      (type (;4;) (func (param "k" string) (result 2)))
      (export (;2;) "delete" (func (type 4)))
    )
  )
  (import "guyu:abi/kv" (instance $guyu:abi/kv (;1;) (type $ty-guyu:abi/kv)))
  (type $ty-guyu:abi/http (;2;)
    (instance
      (type (;0;) (tuple string string))
      (type (;1;) (list 0))
      (type (;2;) (list u8))
      (type (;3;) (option 2))
      (type (;4;) (option u32))
      (type (;5;) (record (field "method" string) (field "url" string) (field "headers" 1) (field "body" 3) (field "timeout-ms" 4)))
      (export (;6;) "http-request" (type (eq 5)))
      (type (;7;) (record (field "status" u16) (field "headers" 1) (field "body" 2)))
      (export (;8;) "http-response" (type (eq 7)))
      (type (;9;) (variant (case "denied" string) (case "transport" string) (case "timeout")))
      (export (;10;) "http-error" (type (eq 9)))
      (type (;11;) (result 8 (error 10)))
      (type (;12;) (func (param "req" 6) (result 11)))
      (export (;0;) "fetch" (func (type 12)))
      (type (;13;) (result string (error 10)))
      (type (;14;) (func (param "url" string) (param "headers" 1) (param "algorithm" string) (param "label" string) (result 13)))
      (export (;1;) "digest" (func (type 14)))
    )
  )
  (import "guyu:abi/http" (instance $guyu:abi/http (;2;) (type $ty-guyu:abi/http)))
  (type $ty-guyu:abi/log (;3;)
    (instance
      (type (;0;) (func (param "msg" string)))
      (export (;0;) "trace" (func (type 0)))
      (export (;1;) "debug" (func (type 0)))
      (export (;2;) "info" (func (type 0)))
      (export (;3;) "warn" (func (type 0)))
      (export (;4;) "error" (func (type 0)))
    )
  )
  (import "guyu:abi/log" (instance $guyu:abi/log (;3;) (type $ty-guyu:abi/log)))
  (type $ty-guyu:abi/lock (;4;)
    (instance
      (type (;0;) (result (error string)))
      (type (;1;) (func (param "name" string) (result 0)))
      (export (;0;) "acquire" (func (type 1)))
      (export (;1;) "release" (func (type 1)))
    )
  )
  (import "guyu:abi/lock" (instance $guyu:abi/lock (;4;) (type $ty-guyu:abi/lock)))
  (type $ty-guyu:abi/clock (;5;)
    (instance
      (type (;0;) (func (result u64)))
      (export (;0;) "now-ms" (func (type 0)))
      (type (;1;) (func (param "ms" u64)))
      (export (;1;) "sleep-ms" (func (type 1)))
    )
  )
  (import "guyu:abi/clock" (instance $guyu:abi/clock (;5;) (type $ty-guyu:abi/clock)))
  (type $ty-guyu:abi/filesystem (;6;)
    (instance
      (type (;0;) (list u8))
      (type (;1;) (record (field "status" u16) (field "body" 0)))
      (export (;2;) "upload-response" (type (eq 1)))
      (type (;3;) (func (param "base" string) (param "rel" string) (result string)))
      (export (;0;) "join" (func (type 3)))
      (type (;4;) (result (error string)))
      (type (;5;) (func (param "path" string) (result 4)))
      (export (;1;) "create-dir-all" (func (type 5)))
      (type (;6;) (tuple string string))
      (type (;7;) (list 6))
      (type (;8;) (result u64 (error string)))
      (type (;9;) (func (param "url" string) (param "headers" 7) (param "dest" string) (result 8)))
      (export (;2;) "download" (func (type 9)))
      (type (;10;) (func (param "url" string) (param "headers" 7) (param "dest" string) (param "offset" u64) (result 8)))
      (export (;3;) "download-range" (func (type 10)))
      (type (;11;) (result 2 (error string)))
      (type (;12;) (func (param "src" string) (param "url" string) (param "method" string) (param "headers" 7) (result 11)))
      (export (;4;) "upload" (func (type 12)))
      (type (;13;) (func (param "src" string) (param "url" string) (param "method" string) (param "headers" 7) (param "offset" u64) (param "length" u64) (param "total" u64) (result 11)))
      (export (;5;) "upload-range" (func (type 13)))
      (type (;14;) (func (param "path" string) (result bool)))
      (export (;6;) "exists" (func (type 14)))
      (type (;15;) (func (param "path" string) (result 8)))
      (export (;7;) "size" (func (type 15)))
      (type (;16;) (result string (error string)))
      (type (;17;) (func (param "path" string) (param "algorithm" string) (result 16)))
      (export (;8;) "digest" (func (type 17)))
      (export (;9;) "remove" (func (type 5)))
      (type (;18;) (list string))
      (type (;19;) (result 18 (error string)))
      (type (;20;) (func (param "path" string) (result 19)))
      (export (;10;) "list-dir" (func (type 20)))
      (type (;21;) (result 0 (error string)))
      (type (;22;) (func (param "path" string) (result 21)))
      (export (;11;) "read" (func (type 22)))
      (type (;23;) (func (param "path" string) (param "data" 0) (result 4)))
      (export (;12;) "write" (func (type 23)))
    )
  )
  (import "guyu:abi/filesystem" (instance $guyu:abi/filesystem (;6;) (type $ty-guyu:abi/filesystem)))
  (alias export $guyu:abi/types "step-input" (type $step-input (;7;)))
  (import "step-input" (type $"#type8 step-input" (@name "step-input") (;8;) (eq $step-input)))
  (alias export $guyu:abi/types "step-result" (type $step-result (;9;)))
  (import "step-result" (type $"#type10 step-result" (@name "step-result") (;10;) (eq $step-result)))
  (alias export $guyu:abi/types "call-context" (type $call-context (;11;)))
  (import "call-context" (type $"#type12 call-context" (@name "call-context") (;12;) (eq $call-context)))
  (core module $main (;0;)
    (type (;0;) (func (param i32 i32 i32)))
    (type (;1;) (func (param i32 i32 i32 i32 i32)))
    (type (;2;) (func (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (type (;3;) (func (param i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (type (;4;) (func (param i32 i32)))
    (type (;5;) (func (result i64)))
    (type (;6;) (func (param i64)))
    (type (;7;) (func (param i32 i32 i32 i32 i32 i32 i32)))
    (type (;8;) (func (param i32 i32 i32 i32 i32 i32 i64 i32)))
    (type (;9;) (func (param i32 i32 i32 i32 i32 i32 i32 i32 i64 i64 i64 i32)))
    (type (;10;) (func (param i32 i32) (result i32)))
    (type (;11;) (func (param i32) (result i32)))
    (type (;12;) (func (param i32)))
    (type (;13;) (func (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32) (result i32)))
    (type (;14;) (func (param i32 i32 i32 i32) (result i32)))
    (type (;15;) (func))
    (import "cm32p2|guyu:abi/kv" "get" (func (;0;) (type 0) (param i32 i32 i32)))
    (import "cm32p2|guyu:abi/kv" "set" (func (;1;) (type 1) (param i32 i32 i32 i32 i32)))
    (import "cm32p2|guyu:abi/kv" "delete" (func (;2;) (type 0) (param i32 i32 i32)))
    (import "cm32p2|guyu:abi/http" "fetch" (func (;3;) (type 2) (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (import "cm32p2|guyu:abi/http" "digest" (func (;4;) (type 3) (param i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (import "cm32p2|guyu:abi/log" "trace" (func (;5;) (type 4) (param i32 i32)))
    (import "cm32p2|guyu:abi/log" "debug" (func (;6;) (type 4) (param i32 i32)))
    (import "cm32p2|guyu:abi/log" "info" (func (;7;) (type 4) (param i32 i32)))
    (import "cm32p2|guyu:abi/log" "warn" (func (;8;) (type 4) (param i32 i32)))
    (import "cm32p2|guyu:abi/log" "error" (func (;9;) (type 4) (param i32 i32)))
    (import "cm32p2|guyu:abi/lock" "acquire" (func (;10;) (type 0) (param i32 i32 i32)))
    (import "cm32p2|guyu:abi/lock" "release" (func (;11;) (type 0) (param i32 i32 i32)))
    (import "cm32p2|guyu:abi/clock" "now-ms" (func (;12;) (type 5) (result i64)))
    (import "cm32p2|guyu:abi/clock" "sleep-ms" (func (;13;) (type 6) (param i64)))
    (import "cm32p2|guyu:abi/filesystem" "join" (func (;14;) (type 1) (param i32 i32 i32 i32 i32)))
    (import "cm32p2|guyu:abi/filesystem" "create-dir-all" (func (;15;) (type 0) (param i32 i32 i32)))
    (import "cm32p2|guyu:abi/filesystem" "download" (func (;16;) (type 7) (param i32 i32 i32 i32 i32 i32 i32)))
    (import "cm32p2|guyu:abi/filesystem" "download-range" (func (;17;) (type 8) (param i32 i32 i32 i32 i32 i32 i64 i32)))
    (import "cm32p2|guyu:abi/filesystem" "upload" (func (;18;) (type 3) (param i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (import "cm32p2|guyu:abi/filesystem" "upload-range" (func (;19;) (type 9) (param i32 i32 i32 i32 i32 i32 i32 i32 i64 i64 i64 i32)))
    (import "cm32p2|guyu:abi/filesystem" "exists" (func (;20;) (type 10) (param i32 i32) (result i32)))
    (import "cm32p2|guyu:abi/filesystem" "size" (func (;21;) (type 0) (param i32 i32 i32)))
    (import "cm32p2|guyu:abi/filesystem" "digest" (func (;22;) (type 1) (param i32 i32 i32 i32 i32)))
    (import "cm32p2|guyu:abi/filesystem" "remove" (func (;23;) (type 0) (param i32 i32 i32)))
    (import "cm32p2|guyu:abi/filesystem" "list-dir" (func (;24;) (type 0) (param i32 i32 i32)))
    (import "cm32p2|guyu:abi/filesystem" "read" (func (;25;) (type 0) (param i32 i32 i32)))
    (import "cm32p2|guyu:abi/filesystem" "write" (func (;26;) (type 1) (param i32 i32 i32 i32 i32)))
    (memory (;0;) 0)
    (export "cm32p2||run" (func 27))
    (export "cm32p2||run_post" (func 28))
    (export "cm32p2||act" (func 29))
    (export "cm32p2||act_post" (func 30))
    (export "cm32p2_memory" (memory 0))
    (export "cm32p2_realloc" (func 31))
    (export "cm32p2_initialize" (func 32))
    (func (;27;) (type 11) (param i32) (result i32)
      (local i32)
      (local.set 0 (i32.const 0))
      (block $done
        (loop $busy
          (br_if $done (i32.ge_u (local.get 0) (i32.const 200000000)))
          (local.set 0 (i32.add (local.get 0) (i32.const 1)))
          (br $busy)
        )
      )
      unreachable
    )
    (func (;28;) (type 12) (param i32))
    (func (;29;) (type 13) (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32) (result i32)
      unreachable
    )
    (func (;30;) (type 12) (param i32))
    (func (;31;) (type 14) (param i32 i32 i32 i32) (result i32)
      unreachable
    )
    (func (;32;) (type 15))
    (@producers
      (processed-by "wit-component" "0.264.0")
    )
  )
  (core module $wit-component-shim-module (;1;)
    (type (;0;) (func (param i32 i32 i32)))
    (type (;1;) (func (param i32 i32 i32 i32 i32)))
    (type (;2;) (func (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (type (;3;) (func (param i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (type (;4;) (func (param i32 i32)))
    (type (;5;) (func (param i32 i32 i32 i32 i32 i32 i32)))
    (type (;6;) (func (param i32 i32 i32 i32 i32 i32 i64 i32)))
    (type (;7;) (func (param i32 i32 i32 i32 i32 i32 i32 i32 i64 i64 i64 i32)))
    (type (;8;) (func (param i32 i32) (result i32)))
    (table (;0;) 25 25 funcref)
    (export "0" (func $indirect-cm32p2|guyu:abi/kv-get))
    (export "1" (func $indirect-cm32p2|guyu:abi/kv-set))
    (export "2" (func $indirect-cm32p2|guyu:abi/kv-delete))
    (export "3" (func $indirect-cm32p2|guyu:abi/http-fetch))
    (export "4" (func $indirect-cm32p2|guyu:abi/http-digest))
    (export "5" (func $indirect-cm32p2|guyu:abi/log-trace))
    (export "6" (func $indirect-cm32p2|guyu:abi/log-debug))
    (export "7" (func $indirect-cm32p2|guyu:abi/log-info))
    (export "8" (func $indirect-cm32p2|guyu:abi/log-warn))
    (export "9" (func $indirect-cm32p2|guyu:abi/log-error))
    (export "10" (func $indirect-cm32p2|guyu:abi/lock-acquire))
    (export "11" (func $indirect-cm32p2|guyu:abi/lock-release))
    (export "12" (func $indirect-cm32p2|guyu:abi/filesystem-join))
    (export "13" (func $indirect-cm32p2|guyu:abi/filesystem-create-dir-all))
    (export "14" (func $indirect-cm32p2|guyu:abi/filesystem-download))
    (export "15" (func $indirect-cm32p2|guyu:abi/filesystem-download-range))
    (export "16" (func $indirect-cm32p2|guyu:abi/filesystem-upload))
    (export "17" (func $indirect-cm32p2|guyu:abi/filesystem-upload-range))
    (export "18" (func $indirect-cm32p2|guyu:abi/filesystem-exists))
    (export "19" (func $indirect-cm32p2|guyu:abi/filesystem-size))
    (export "20" (func $indirect-cm32p2|guyu:abi/filesystem-digest))
    (export "21" (func $indirect-cm32p2|guyu:abi/filesystem-remove))
    (export "22" (func $indirect-cm32p2|guyu:abi/filesystem-list-dir))
    (export "23" (func $indirect-cm32p2|guyu:abi/filesystem-read))
    (export "24" (func $indirect-cm32p2|guyu:abi/filesystem-write))
    (export "$imports" (table 0))
    (func $indirect-cm32p2|guyu:abi/kv-get (;0;) (type 0) (param i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      i32.const 0
      call_indirect (type 0)
    )
    (func $indirect-cm32p2|guyu:abi/kv-set (;1;) (type 1) (param i32 i32 i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      local.get 3
      local.get 4
      i32.const 1
      call_indirect (type 1)
    )
    (func $indirect-cm32p2|guyu:abi/kv-delete (;2;) (type 0) (param i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      i32.const 2
      call_indirect (type 0)
    )
    (func $indirect-cm32p2|guyu:abi/http-fetch (;3;) (type 2) (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      local.get 3
      local.get 4
      local.get 5
      local.get 6
      local.get 7
      local.get 8
      local.get 9
      local.get 10
      local.get 11
      i32.const 3
      call_indirect (type 2)
    )
    (func $indirect-cm32p2|guyu:abi/http-digest (;4;) (type 3) (param i32 i32 i32 i32 i32 i32 i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      local.get 3
      local.get 4
      local.get 5
      local.get 6
      local.get 7
      local.get 8
      i32.const 4
      call_indirect (type 3)
    )
    (func $indirect-cm32p2|guyu:abi/log-trace (;5;) (type 4) (param i32 i32)
      local.get 0
      local.get 1
      i32.const 5
      call_indirect (type 4)
    )
    (func $indirect-cm32p2|guyu:abi/log-debug (;6;) (type 4) (param i32 i32)
      local.get 0
      local.get 1
      i32.const 6
      call_indirect (type 4)
    )
    (func $indirect-cm32p2|guyu:abi/log-info (;7;) (type 4) (param i32 i32)
      local.get 0
      local.get 1
      i32.const 7
      call_indirect (type 4)
    )
    (func $indirect-cm32p2|guyu:abi/log-warn (;8;) (type 4) (param i32 i32)
      local.get 0
      local.get 1
      i32.const 8
      call_indirect (type 4)
    )
    (func $indirect-cm32p2|guyu:abi/log-error (;9;) (type 4) (param i32 i32)
      local.get 0
      local.get 1
      i32.const 9
      call_indirect (type 4)
    )
    (func $indirect-cm32p2|guyu:abi/lock-acquire (;10;) (type 0) (param i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      i32.const 10
      call_indirect (type 0)
    )
    (func $indirect-cm32p2|guyu:abi/lock-release (;11;) (type 0) (param i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      i32.const 11
      call_indirect (type 0)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-join (;12;) (type 1) (param i32 i32 i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      local.get 3
      local.get 4
      i32.const 12
      call_indirect (type 1)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-create-dir-all (;13;) (type 0) (param i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      i32.const 13
      call_indirect (type 0)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-download (;14;) (type 5) (param i32 i32 i32 i32 i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      local.get 3
      local.get 4
      local.get 5
      local.get 6
      i32.const 14
      call_indirect (type 5)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-download-range (;15;) (type 6) (param i32 i32 i32 i32 i32 i32 i64 i32)
      local.get 0
      local.get 1
      local.get 2
      local.get 3
      local.get 4
      local.get 5
      local.get 6
      local.get 7
      i32.const 15
      call_indirect (type 6)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-upload (;16;) (type 3) (param i32 i32 i32 i32 i32 i32 i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      local.get 3
      local.get 4
      local.get 5
      local.get 6
      local.get 7
      local.get 8
      i32.const 16
      call_indirect (type 3)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-upload-range (;17;) (type 7) (param i32 i32 i32 i32 i32 i32 i32 i32 i64 i64 i64 i32)
      local.get 0
      local.get 1
      local.get 2
      local.get 3
      local.get 4
      local.get 5
      local.get 6
      local.get 7
      local.get 8
      local.get 9
      local.get 10
      local.get 11
      i32.const 17
      call_indirect (type 7)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-exists (;18;) (type 8) (param i32 i32) (result i32)
      local.get 0
      local.get 1
      i32.const 18
      call_indirect (type 8)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-size (;19;) (type 0) (param i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      i32.const 19
      call_indirect (type 0)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-digest (;20;) (type 1) (param i32 i32 i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      local.get 3
      local.get 4
      i32.const 20
      call_indirect (type 1)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-remove (;21;) (type 0) (param i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      i32.const 21
      call_indirect (type 0)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-list-dir (;22;) (type 0) (param i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      i32.const 22
      call_indirect (type 0)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-read (;23;) (type 0) (param i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      i32.const 23
      call_indirect (type 0)
    )
    (func $indirect-cm32p2|guyu:abi/filesystem-write (;24;) (type 1) (param i32 i32 i32 i32 i32)
      local.get 0
      local.get 1
      local.get 2
      local.get 3
      local.get 4
      i32.const 24
      call_indirect (type 1)
    )
    (@producers
      (processed-by "wit-component" "0.264.0")
    )
  )
  (core instance $wit-component-shim-instance (;0;) (instantiate $wit-component-shim-module))
  (alias core export $wit-component-shim-instance "0" (core func $indirect-cm32p2|guyu:abi/kv-get (;0;)))
  (alias core export $wit-component-shim-instance "1" (core func $indirect-cm32p2|guyu:abi/kv-set (;1;)))
  (alias core export $wit-component-shim-instance "2" (core func $indirect-cm32p2|guyu:abi/kv-delete (;2;)))
  (core instance $cm32p2|guyu:abi/kv (;1;)
    (export "get" (func $indirect-cm32p2|guyu:abi/kv-get))
    (export "set" (func $indirect-cm32p2|guyu:abi/kv-set))
    (export "delete" (func $indirect-cm32p2|guyu:abi/kv-delete))
  )
  (alias core export $wit-component-shim-instance "3" (core func $indirect-cm32p2|guyu:abi/http-fetch (;3;)))
  (alias core export $wit-component-shim-instance "4" (core func $indirect-cm32p2|guyu:abi/http-digest (;4;)))
  (core instance $cm32p2|guyu:abi/http (;2;)
    (export "fetch" (func $indirect-cm32p2|guyu:abi/http-fetch))
    (export "digest" (func $indirect-cm32p2|guyu:abi/http-digest))
  )
  (alias core export $wit-component-shim-instance "5" (core func $indirect-cm32p2|guyu:abi/log-trace (;5;)))
  (alias core export $wit-component-shim-instance "6" (core func $indirect-cm32p2|guyu:abi/log-debug (;6;)))
  (alias core export $wit-component-shim-instance "7" (core func $indirect-cm32p2|guyu:abi/log-info (;7;)))
  (alias core export $wit-component-shim-instance "8" (core func $indirect-cm32p2|guyu:abi/log-warn (;8;)))
  (alias core export $wit-component-shim-instance "9" (core func $indirect-cm32p2|guyu:abi/log-error (;9;)))
  (core instance $cm32p2|guyu:abi/log (;3;)
    (export "trace" (func $indirect-cm32p2|guyu:abi/log-trace))
    (export "debug" (func $indirect-cm32p2|guyu:abi/log-debug))
    (export "info" (func $indirect-cm32p2|guyu:abi/log-info))
    (export "warn" (func $indirect-cm32p2|guyu:abi/log-warn))
    (export "error" (func $indirect-cm32p2|guyu:abi/log-error))
  )
  (alias core export $wit-component-shim-instance "10" (core func $indirect-cm32p2|guyu:abi/lock-acquire (;10;)))
  (alias core export $wit-component-shim-instance "11" (core func $indirect-cm32p2|guyu:abi/lock-release (;11;)))
  (core instance $cm32p2|guyu:abi/lock (;4;)
    (export "acquire" (func $indirect-cm32p2|guyu:abi/lock-acquire))
    (export "release" (func $indirect-cm32p2|guyu:abi/lock-release))
  )
  (alias export $guyu:abi/clock "now-ms" (func $now-ms (;0;)))
  (core func $now-ms (;12;) (canon lower (func $now-ms)))
  (alias export $guyu:abi/clock "sleep-ms" (func $sleep-ms (;1;)))
  (core func $sleep-ms (;13;) (canon lower (func $sleep-ms)))
  (core instance $cm32p2|guyu:abi/clock (;5;)
    (export "now-ms" (func $now-ms))
    (export "sleep-ms" (func $sleep-ms))
  )
  (alias core export $wit-component-shim-instance "12" (core func $indirect-cm32p2|guyu:abi/filesystem-join (;14;)))
  (alias core export $wit-component-shim-instance "13" (core func $indirect-cm32p2|guyu:abi/filesystem-create-dir-all (;15;)))
  (alias core export $wit-component-shim-instance "14" (core func $indirect-cm32p2|guyu:abi/filesystem-download (;16;)))
  (alias core export $wit-component-shim-instance "15" (core func $indirect-cm32p2|guyu:abi/filesystem-download-range (;17;)))
  (alias core export $wit-component-shim-instance "16" (core func $indirect-cm32p2|guyu:abi/filesystem-upload (;18;)))
  (alias core export $wit-component-shim-instance "17" (core func $indirect-cm32p2|guyu:abi/filesystem-upload-range (;19;)))
  (alias core export $wit-component-shim-instance "18" (core func $indirect-cm32p2|guyu:abi/filesystem-exists (;20;)))
  (alias core export $wit-component-shim-instance "19" (core func $indirect-cm32p2|guyu:abi/filesystem-size (;21;)))
  (alias core export $wit-component-shim-instance "20" (core func $indirect-cm32p2|guyu:abi/filesystem-digest (;22;)))
  (alias core export $wit-component-shim-instance "21" (core func $indirect-cm32p2|guyu:abi/filesystem-remove (;23;)))
  (alias core export $wit-component-shim-instance "22" (core func $indirect-cm32p2|guyu:abi/filesystem-list-dir (;24;)))
  (alias core export $wit-component-shim-instance "23" (core func $indirect-cm32p2|guyu:abi/filesystem-read (;25;)))
  (alias core export $wit-component-shim-instance "24" (core func $indirect-cm32p2|guyu:abi/filesystem-write (;26;)))
  (core instance $cm32p2|guyu:abi/filesystem (;6;)
    (export "join" (func $indirect-cm32p2|guyu:abi/filesystem-join))
    (export "create-dir-all" (func $indirect-cm32p2|guyu:abi/filesystem-create-dir-all))
    (export "download" (func $indirect-cm32p2|guyu:abi/filesystem-download))
    (export "download-range" (func $indirect-cm32p2|guyu:abi/filesystem-download-range))
    (export "upload" (func $indirect-cm32p2|guyu:abi/filesystem-upload))
    (export "upload-range" (func $indirect-cm32p2|guyu:abi/filesystem-upload-range))
    (export "exists" (func $indirect-cm32p2|guyu:abi/filesystem-exists))
    (export "size" (func $indirect-cm32p2|guyu:abi/filesystem-size))
    (export "digest" (func $indirect-cm32p2|guyu:abi/filesystem-digest))
    (export "remove" (func $indirect-cm32p2|guyu:abi/filesystem-remove))
    (export "list-dir" (func $indirect-cm32p2|guyu:abi/filesystem-list-dir))
    (export "read" (func $indirect-cm32p2|guyu:abi/filesystem-read))
    (export "write" (func $indirect-cm32p2|guyu:abi/filesystem-write))
  )
  (core instance $main (;7;) (instantiate $main
      (with "cm32p2|guyu:abi/kv" (instance $cm32p2|guyu:abi/kv))
      (with "cm32p2|guyu:abi/http" (instance $cm32p2|guyu:abi/http))
      (with "cm32p2|guyu:abi/log" (instance $cm32p2|guyu:abi/log))
      (with "cm32p2|guyu:abi/lock" (instance $cm32p2|guyu:abi/lock))
      (with "cm32p2|guyu:abi/clock" (instance $cm32p2|guyu:abi/clock))
      (with "cm32p2|guyu:abi/filesystem" (instance $cm32p2|guyu:abi/filesystem))
    )
  )
  (alias core export $main "cm32p2_memory" (core memory $memory (;0;)))
  (core module $wit-component-fixup (;2;)
    (type (;0;) (func (param i32 i32 i32)))
    (type (;1;) (func (param i32 i32 i32 i32 i32)))
    (type (;2;) (func (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (type (;3;) (func (param i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (type (;4;) (func (param i32 i32)))
    (type (;5;) (func (param i32 i32 i32 i32 i32 i32 i32)))
    (type (;6;) (func (param i32 i32 i32 i32 i32 i32 i64 i32)))
    (type (;7;) (func (param i32 i32 i32 i32 i32 i32 i32 i32 i64 i64 i64 i32)))
    (type (;8;) (func (param i32 i32) (result i32)))
    (type (;9;) (func))
    (import "actual" "0" (func $0 (;0;) (type 0) (param i32 i32 i32)))
    (import "actual" "1" (func $1 (;1;) (type 1) (param i32 i32 i32 i32 i32)))
    (import "actual" "2" (func $2 (;2;) (type 0) (param i32 i32 i32)))
    (import "actual" "3" (func $3 (;3;) (type 2) (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (import "actual" "4" (func $4 (;4;) (type 3) (param i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (import "actual" "5" (func $5 (;5;) (type 4) (param i32 i32)))
    (import "actual" "6" (func $6 (;6;) (type 4) (param i32 i32)))
    (import "actual" "7" (func $7 (;7;) (type 4) (param i32 i32)))
    (import "actual" "8" (func $8 (;8;) (type 4) (param i32 i32)))
    (import "actual" "9" (func $9 (;9;) (type 4) (param i32 i32)))
    (import "actual" "10" (func $10 (;10;) (type 0) (param i32 i32 i32)))
    (import "actual" "11" (func $11 (;11;) (type 0) (param i32 i32 i32)))
    (import "actual" "12" (func $12 (;12;) (type 1) (param i32 i32 i32 i32 i32)))
    (import "actual" "13" (func $13 (;13;) (type 0) (param i32 i32 i32)))
    (import "actual" "14" (func $14 (;14;) (type 5) (param i32 i32 i32 i32 i32 i32 i32)))
    (import "actual" "15" (func $15 (;15;) (type 6) (param i32 i32 i32 i32 i32 i32 i64 i32)))
    (import "actual" "16" (func $16 (;16;) (type 3) (param i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (import "actual" "17" (func $17 (;17;) (type 7) (param i32 i32 i32 i32 i32 i32 i32 i32 i64 i64 i64 i32)))
    (import "actual" "18" (func $18 (;18;) (type 8) (param i32 i32) (result i32)))
    (import "actual" "19" (func $19 (;19;) (type 0) (param i32 i32 i32)))
    (import "actual" "20" (func $20 (;20;) (type 1) (param i32 i32 i32 i32 i32)))
    (import "actual" "21" (func $21 (;21;) (type 0) (param i32 i32 i32)))
    (import "actual" "22" (func $22 (;22;) (type 0) (param i32 i32 i32)))
    (import "actual" "23" (func $23 (;23;) (type 0) (param i32 i32 i32)))
    (import "actual" "24" (func $24 (;24;) (type 1) (param i32 i32 i32 i32 i32)))
    (import "main" "cm32p2_initialize" (func $cm32p2_initialize (;25;) (type 9)))
    (import "shim" "$imports" (table (;0;) 25 25 funcref))
    (start $cm32p2_initialize)
    (elem (;0;) (i32.const 0) func $0 $1 $2 $3 $4 $5 $6 $7 $8 $9 $10 $11 $12 $13 $14 $15 $16 $17 $18 $19 $20 $21 $22 $23 $24)
    (@producers
      (processed-by "wit-component" "0.264.0")
    )
  )
  (alias export $guyu:abi/kv "get" (func $get (;2;)))
  (alias core export $main "cm32p2_realloc" (core func $cm32p2_realloc (;27;)))
  (core func $"#core-func28 indirect-cm32p2|guyu:abi/kv-get" (@name "indirect-cm32p2|guyu:abi/kv-get") (;28;) (canon lower (func $get) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/kv "set" (func $set (;3;)))
  (core func $"#core-func29 indirect-cm32p2|guyu:abi/kv-set" (@name "indirect-cm32p2|guyu:abi/kv-set") (;29;) (canon lower (func $set) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/kv "delete" (func $delete (;4;)))
  (core func $"#core-func30 indirect-cm32p2|guyu:abi/kv-delete" (@name "indirect-cm32p2|guyu:abi/kv-delete") (;30;) (canon lower (func $delete) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/http "fetch" (func $fetch (;5;)))
  (core func $"#core-func31 indirect-cm32p2|guyu:abi/http-fetch" (@name "indirect-cm32p2|guyu:abi/http-fetch") (;31;) (canon lower (func $fetch) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/http "digest" (func $digest (;6;)))
  (core func $"#core-func32 indirect-cm32p2|guyu:abi/http-digest" (@name "indirect-cm32p2|guyu:abi/http-digest") (;32;) (canon lower (func $digest) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/log "trace" (func $trace (;7;)))
  (core func $"#core-func33 indirect-cm32p2|guyu:abi/log-trace" (@name "indirect-cm32p2|guyu:abi/log-trace") (;33;) (canon lower (func $trace) (memory $memory) string-encoding=utf8))
  (alias export $guyu:abi/log "debug" (func $debug (;8;)))
  (core func $"#core-func34 indirect-cm32p2|guyu:abi/log-debug" (@name "indirect-cm32p2|guyu:abi/log-debug") (;34;) (canon lower (func $debug) (memory $memory) string-encoding=utf8))
  (alias export $guyu:abi/log "info" (func $info (;9;)))
  (core func $"#core-func35 indirect-cm32p2|guyu:abi/log-info" (@name "indirect-cm32p2|guyu:abi/log-info") (;35;) (canon lower (func $info) (memory $memory) string-encoding=utf8))
  (alias export $guyu:abi/log "warn" (func $warn (;10;)))
  (core func $"#core-func36 indirect-cm32p2|guyu:abi/log-warn" (@name "indirect-cm32p2|guyu:abi/log-warn") (;36;) (canon lower (func $warn) (memory $memory) string-encoding=utf8))
  (alias export $guyu:abi/log "error" (func $error (;11;)))
  (core func $"#core-func37 indirect-cm32p2|guyu:abi/log-error" (@name "indirect-cm32p2|guyu:abi/log-error") (;37;) (canon lower (func $error) (memory $memory) string-encoding=utf8))
  (alias export $guyu:abi/lock "acquire" (func $acquire (;12;)))
  (core func $"#core-func38 indirect-cm32p2|guyu:abi/lock-acquire" (@name "indirect-cm32p2|guyu:abi/lock-acquire") (;38;) (canon lower (func $acquire) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/lock "release" (func $release (;13;)))
  (core func $"#core-func39 indirect-cm32p2|guyu:abi/lock-release" (@name "indirect-cm32p2|guyu:abi/lock-release") (;39;) (canon lower (func $release) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "join" (func $join (;14;)))
  (core func $"#core-func40 indirect-cm32p2|guyu:abi/filesystem-join" (@name "indirect-cm32p2|guyu:abi/filesystem-join") (;40;) (canon lower (func $join) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "create-dir-all" (func $create-dir-all (;15;)))
  (core func $"#core-func41 indirect-cm32p2|guyu:abi/filesystem-create-dir-all" (@name "indirect-cm32p2|guyu:abi/filesystem-create-dir-all") (;41;) (canon lower (func $create-dir-all) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "download" (func $download (;16;)))
  (core func $"#core-func42 indirect-cm32p2|guyu:abi/filesystem-download" (@name "indirect-cm32p2|guyu:abi/filesystem-download") (;42;) (canon lower (func $download) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "download-range" (func $download-range (;17;)))
  (core func $"#core-func43 indirect-cm32p2|guyu:abi/filesystem-download-range" (@name "indirect-cm32p2|guyu:abi/filesystem-download-range") (;43;) (canon lower (func $download-range) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "upload" (func $upload (;18;)))
  (core func $"#core-func44 indirect-cm32p2|guyu:abi/filesystem-upload" (@name "indirect-cm32p2|guyu:abi/filesystem-upload") (;44;) (canon lower (func $upload) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "upload-range" (func $upload-range (;19;)))
  (core func $"#core-func45 indirect-cm32p2|guyu:abi/filesystem-upload-range" (@name "indirect-cm32p2|guyu:abi/filesystem-upload-range") (;45;) (canon lower (func $upload-range) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "exists" (func $exists (;20;)))
  (core func $"#core-func46 indirect-cm32p2|guyu:abi/filesystem-exists" (@name "indirect-cm32p2|guyu:abi/filesystem-exists") (;46;) (canon lower (func $exists) (memory $memory) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "size" (func $size (;21;)))
  (core func $"#core-func47 indirect-cm32p2|guyu:abi/filesystem-size" (@name "indirect-cm32p2|guyu:abi/filesystem-size") (;47;) (canon lower (func $size) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "digest" (func $"#func22 digest" (@name "digest") (;22;)))
  (core func $"#core-func48 indirect-cm32p2|guyu:abi/filesystem-digest" (@name "indirect-cm32p2|guyu:abi/filesystem-digest") (;48;) (canon lower (func $"#func22 digest") (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "remove" (func $remove (;23;)))
  (core func $"#core-func49 indirect-cm32p2|guyu:abi/filesystem-remove" (@name "indirect-cm32p2|guyu:abi/filesystem-remove") (;49;) (canon lower (func $remove) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "list-dir" (func $list-dir (;24;)))
  (core func $"#core-func50 indirect-cm32p2|guyu:abi/filesystem-list-dir" (@name "indirect-cm32p2|guyu:abi/filesystem-list-dir") (;50;) (canon lower (func $list-dir) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "read" (func $read (;25;)))
  (core func $"#core-func51 indirect-cm32p2|guyu:abi/filesystem-read" (@name "indirect-cm32p2|guyu:abi/filesystem-read") (;51;) (canon lower (func $read) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (alias export $guyu:abi/filesystem "write" (func $write (;26;)))
  (core func $"#core-func52 indirect-cm32p2|guyu:abi/filesystem-write" (@name "indirect-cm32p2|guyu:abi/filesystem-write") (;52;) (canon lower (func $write) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8))
  (core instance $actual (;8;)
    (export "0" (func $"#core-func28 indirect-cm32p2|guyu:abi/kv-get"))
    (export "1" (func $"#core-func29 indirect-cm32p2|guyu:abi/kv-set"))
    (export "2" (func $"#core-func30 indirect-cm32p2|guyu:abi/kv-delete"))
    (export "3" (func $"#core-func31 indirect-cm32p2|guyu:abi/http-fetch"))
    (export "4" (func $"#core-func32 indirect-cm32p2|guyu:abi/http-digest"))
    (export "5" (func $"#core-func33 indirect-cm32p2|guyu:abi/log-trace"))
    (export "6" (func $"#core-func34 indirect-cm32p2|guyu:abi/log-debug"))
    (export "7" (func $"#core-func35 indirect-cm32p2|guyu:abi/log-info"))
    (export "8" (func $"#core-func36 indirect-cm32p2|guyu:abi/log-warn"))
    (export "9" (func $"#core-func37 indirect-cm32p2|guyu:abi/log-error"))
    (export "10" (func $"#core-func38 indirect-cm32p2|guyu:abi/lock-acquire"))
    (export "11" (func $"#core-func39 indirect-cm32p2|guyu:abi/lock-release"))
    (export "12" (func $"#core-func40 indirect-cm32p2|guyu:abi/filesystem-join"))
    (export "13" (func $"#core-func41 indirect-cm32p2|guyu:abi/filesystem-create-dir-all"))
    (export "14" (func $"#core-func42 indirect-cm32p2|guyu:abi/filesystem-download"))
    (export "15" (func $"#core-func43 indirect-cm32p2|guyu:abi/filesystem-download-range"))
    (export "16" (func $"#core-func44 indirect-cm32p2|guyu:abi/filesystem-upload"))
    (export "17" (func $"#core-func45 indirect-cm32p2|guyu:abi/filesystem-upload-range"))
    (export "18" (func $"#core-func46 indirect-cm32p2|guyu:abi/filesystem-exists"))
    (export "19" (func $"#core-func47 indirect-cm32p2|guyu:abi/filesystem-size"))
    (export "20" (func $"#core-func48 indirect-cm32p2|guyu:abi/filesystem-digest"))
    (export "21" (func $"#core-func49 indirect-cm32p2|guyu:abi/filesystem-remove"))
    (export "22" (func $"#core-func50 indirect-cm32p2|guyu:abi/filesystem-list-dir"))
    (export "23" (func $"#core-func51 indirect-cm32p2|guyu:abi/filesystem-read"))
    (export "24" (func $"#core-func52 indirect-cm32p2|guyu:abi/filesystem-write"))
  )
  (core instance $fixup (;9;) (instantiate $wit-component-fixup
      (with "actual" (instance $actual))
      (with "main" (instance $main))
      (with "shim" (instance $wit-component-shim-instance))
    )
  )
  (type (;13;) (result $"#type10 step-result" (error string)))
  (type (;14;) (func (param "input" $"#type8 step-input") (param "ctx" $"#type12 call-context") (result 13)))
  (alias core export $main "cm32p2||run" (core func $cm32p2||run (;53;)))
  (alias core export $main "cm32p2||run_post" (core func $cm32p2||run_post (;54;)))
  (func $run (;27;) (type 14) (canon lift (core func $cm32p2||run) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8 (post-return $cm32p2||run_post)))
  (export $"#func28 run" (@name "run") (;28;) "run" (func $run))
  (type (;15;) (result string (error string)))
  (type (;16;) (func (param "name" string) (param "ctx" $"#type12 call-context") (result 15)))
  (alias core export $main "cm32p2||act" (core func $cm32p2||act (;55;)))
  (alias core export $main "cm32p2||act_post" (core func $cm32p2||act_post (;56;)))
  (func $act (;29;) (type 16) (canon lift (core func $cm32p2||act) (memory $memory) (realloc $cm32p2_realloc) string-encoding=utf8 (post-return $cm32p2||act_post)))
  (export $"#func30 act" (@name "act") (;30;) "act" (func $act))
  (@producers
    (processed-by "wit-component" "0.264.0")
  )
)
