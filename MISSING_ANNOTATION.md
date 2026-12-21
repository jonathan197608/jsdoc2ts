# MISSING_ANNOTATION

口径：只算声明式函数（导出函数 / 入口 main / 具名函数）的 param+ret 槽。
箭头函数的形参由调用点上下文定型，不吃 TS7006，单列统计、不进债务清单。

语料 433 个文件。声明式函数 1256 个 / 3206 个槽：JSDoc 声明 2524（78.7%），局部推断 89，显式 any 593（18.5%）。

对照：箭头函数 1454 个 / 2528 个槽，其中 any 1487（58.8%，上下文定型待 M3 `bun --aot` 复核）。

| 侧（全量，含箭头） | 总 | JSDoc | 推断 | any |
|---|---|---|---|---|
| param | 3024 | 1605 | 1 | 1418 |
| ret | 2710 | 1003 | 1045 | 662 |

债务共 593 处：边界缺口（必须补标注）75 处，非边界（可留 any，只做配额收敛）518 处。

## 边界缺口

| 文件:行 | 函数 | 槽 | 侧 |
|---|---|---|---|
| func/ai_offer_list.js:9 | main | req | param |
| func/control_address_gps.js:10 | main | req | param |
| func/control_address_gps_limit.js:10 | main | req | param |
| func/control_address_include.js:24 | main | req | param |
| func/control_address_include.js:24 | main | $ret | ret |
| func/control_address_list.js:60 | main | $ret | ret |
| func/control_age_16.js:8 | main | req | param |
| func/control_age_60.js:8 | main | req | param |
| func/control_agent_in_province.js:11 | main | $ret | ret |
| func/control_auto_blacklist.js:12 | main | req | param |
| func/control_black_id.js:15 | main | req | param |
| func/control_black_job_num.js:9 | main | req | param |
| func/control_broadband_spec_check.js:9 | main | req | param |
| func/control_channel_repeat.js:33 | main | $ret | ret |
| func/control_connect_to_gzctpay.js:10 | main | $ret | ret |
| func/control_counterfraud.js:9 | main | req | param |
| func/control_crm_risk_customer.js:9 | main | req | param |
| func/control_defense_label_verification.js:18 | main | req | param |
| func/control_defense_label_verification.js:18 | main | $ret | ret |
| func/control_delivery_address_repeat.js:10 | main | req | param |
| func/control_ditribute_type.js:19 | main | $ret | ret |
| func/control_id_card.js:9 | main | req | param |
| func/control_id_card.js:9 | main | $ret | ret |
| func/control_mobile_repeat.js:20 | main | req | param |
| func/control_mobile_repeat.js:20 | main | $ret | ret |
| func/control_mt_rider.js:9 | main | req | param |
| func/control_not_repeat_handling.js:18 | main | req | param |
| func/control_not_repeat_handling.js:18 | main | $ret | ret |
| func/control_phone.js:8 | main | req | param |
| func/control_phone_api.js:10 | main | req | param |
| func/control_phone_api.js:10 | main | $ret | ret |
| func/control_phone_segment.js:10 | main | req | param |
| func/control_product_address.js:8 | main | req | param |
| func/control_query_nums.js:25 | main | req | param |
| func/control_query_nums.js:25 | main | $ret | ret |
| func/control_realname_location_check.js:10 | main | req | param |
| func/control_rela_agent_in_province.js:11 | main | $ret | ret |
| func/control_remove_blacklist.js:9 | main | req | param |
| func/control_repeat_order.js:11 | main | req | param |
| func/control_repeat_order.js:11 | main | $ret | ret |
| func/control_repeat_order_2.js:11 | main | $ret | ret |
| func/control_repeat_product_accept.js:20 | main | req | param |
| func/control_repeat_product_accept.js:20 | main | $ret | ret |
| func/control_repeat_ydsource.js:14 | main | req | param |
| func/control_rider_info_examine.js:8 | main | $ret | ret |
| func/control_school_location_check.js:10 | main | req | param |
| func/control_similar_address.js:10 | main | req | param |
| func/control_special_channel_repeat_examine.js:9 | main | req | param |
| func/control_special_product_check.js:20 | main | req | param |
| func/control_special_product_check.js:20 | main | $ret | ret |
| func/control_stock_increase.js:9 | main | req | param |
| func/control_stock_increase.js:9 | main | $ret | ret |
| func/control_yff_repeat_order.js:11 | main | req | param |
| func/user_trans.js:14 | main | req | param |
| js/ai.js:239 | AINotify | code | param |
| js/ai.js:772 | updateAIStatus | $ret | ret |
| js/async.js:99 | golangThrow | $ret | ret |
| js/pay.js:440 | updateSigningSerial | code | param |
| js/pay.js:440 | updateSigningSerial | serial | param |
| js/sync.js:219 | getStayTime | start | param |
| js/sync.js:454 | toStr | raw | param |
| js/sync.js:465 | escapeStr | raw | param |
| js/util.js:1004 | removeEmpty | obj | param |
| js/util.js:1004 | removeEmpty | $ret | ret |
| routes/130.js:12 | route | $ret | ret |
| routes/15复机失败.js:14 | route | code | param |
| routes/15复机成功.js:13 | route | code | param |
| routes/163交付不成功.js:13 | route | code | param |
| routes/163交付成功.js:14 | route | code | param |
| routes/171.js:11 | route | {extra} | param |
| routes/172.js:8 | route | code | param |
| routes/18停机成功.js:13 | route | code | param |
| routes/46.js:106 | main | $ret | ret |
| routes/57自动领单.js:11 | route | code | param |
| routes/66.js:9 | route | code | param |

## 非边界（配额项，按文件聚合）

| 文件 | 条数 |
|---|---|
| func/ai_gen.js | 57 |
| func/control_counterfraud.js | 18 |
| func/create_intenorder.js | 16 |
| func/create_order.js | 10 |
| func/create_patch.js | 7 |
| func/create_sms.js | 1 |
| func/create_workbench531.js | 56 |
| func/create_zdOrder.js | 4 |
| func/logistics_reserve.js | 35 |
| func/man_set_status.js | 3 |
| func/remind_task.js | 1 |
| func/user_control.js | 2 |
| js/ai.js | 1 |
| js/sync.js | 4 |
| js/util.js | 1 |
| routes/10.js | 8 |
| routes/109.js | 3 |
| routes/11.js | 7 |
| routes/110.js | 1 |
| routes/112.js | 28 |
| routes/118.js | 30 |
| routes/128审核确认.js | 4 |
| routes/130.js | 3 |
| routes/13过收费成功.js | 1 |
| routes/146.js | 1 |
| routes/150.js | 1 |
| routes/164.js | 6 |
| routes/165.js | 8 |
| routes/167.js | 1 |
| routes/17.js | 2 |
| routes/172.js | 10 |
| routes/174上传三照成功.js | 2 |
| routes/178.js | 10 |
| routes/182.js | 33 |
| routes/184.js | 1 |
| routes/20.js | 1 |
| routes/23.js | 4 |
| routes/34.js | 10 |
| routes/36打印成功.js | 2 |
| routes/4.js | 2 |
| routes/46.js | 15 |
| routes/47.js | 23 |
| routes/54.js | 1 |
| routes/58.js | 4 |
| routes/59.js | 1 |
| routes/63开始测试.js | 2 |
| routes/66.js | 8 |
| routes/72.js | 16 |
| routes/74.js | 1 |
| routes/91.js | 41 |
| routes/94.js | 2 |
| routes/完成身份实名.js | 1 |
| routes/整单作废.js | 1 |
| routes/跟踪号码状态.js | 1 |
| routes/退费审核流程.js | 3 |
| routes/配货异常.js | 2 |
| routes/重新获取电子协议.js | 1 |

## L4 投影

调用点 285 个，解析成功 285，形状 285 张（每张 = 根变量整个对象，别名保留），访问字段 1405 个；动态选择集 5 个（`${...}`，停降）。

SDL 漂移字段 12 个（语料选了 schema 里没有的键，多为 Facet 键袋），示例：

- func/create_workbench531.js:2540 missing_field Facet.house_pk
- func/create_workbench531.js:2540 missing_field Facet.building_name_alias
- func/create_workbench531.js:2540 missing_field Facet.unit
- func/create_workbench531.js:2540 missing_field Facet.unit_alias
- func/create_workbench531.js:2540 missing_field Facet.floor
- func/create_workbench531.js:2540 missing_field Facet.floor_alias
- func/create_workbench531.js:2540 missing_field Facet.house_no
- func/create_workbench531.js:2540 missing_field Facet.house_no_alias
- func/create_workbench531.js:2628 missing_field Facet.com_name_list
- func/create_workbench531.js:2628 missing_field Facet.team_json
- func/create_workbench531.js:2656 missing_field Facet.community_pk
- func/create_workbench531.js:2656 missing_field Facet.booking_json

已定型形状示例（可直接贴进 `.ts`）：

- `AiGen_queryResp_L44` → `{ q: Array<{ product_attribute_pk?: string; pa_aicode?: string }> }`
- `ControlAccept_result_L39` → `{ product: Array<{ product_pk?: string; payment_type?: string; product_agent_authorities_limit?: Array<string>; product_agent_authorities?: Array<string>; saler_authorities?: Array<string> }> }`
- `ControlAddressGpsLimit_resp1_L66` → `{ golang: Record<string, any> }`
- `ControlAddressGpsLimit_resp2_L162` → `{ q1: any }`
- `ControlAddressInclude_result_L142` → `{ q: Array<{ district_name?: string }> }`

## 具名类型

声明侧 3206 个槽里，具名类型分三类：业务类型（`[types] opaque`，按 `Record<string, any>`）0 处、JSDoc 类型串损坏 6 处、真正未声明 5 处。


### JSDoc 类型串损坏（需改注释）

- func/control_auto_blacklist.js:151 getSets ret:$ret 的 JSDoc 类型不是类型名（Set<string>…）→ 记为 any，需改注释
- js/order_data.js:143 searchAllCard param:callback 的 JSDoc 类型不是类型名（NumberCard,phoneType:String)…）→ 记为 any，需改注释
- js/pay.js:157 payQuerySign ret:$ret 的 JSDoc 类型不是类型名（string, signInValid: string, signNumList: [{signNum: string,…）→ 记为 any，需改注释
- js/pay.js:176 qrySignBySeq ret:$ret 的 JSDoc 类型不是类型名（string, signInValid: null, signNumList: [{signNum: string, s…）→ 记为 any，需改注释
- js/pay.js:386 WXTSApplyUser ret:$ret 的 JSDoc 类型不是类型名（string, Value: string},{Key: string, Value: string},{Key: st…）→ 记为 any，需改注释
- js/util.js:796 base64Encode ret:$ret 的 JSDoc 类型不是类型名（promise<string>…）→ 记为 any，需改注释

### 未声明类型（需 @typedef 或改注释）

- js/realname.js:676 saveBusinessNumberUpdate param:type 引用了未声明的命名类型 type
- js/sync.js:346 expr#346 param:script 引用了未声明的命名类型 ifback
- js/sync.js:361 expr#361 param:callBack 引用了未声明的命名类型 scriptCallback
- js/sync.js:386 expr#386 param:script 引用了未声明的命名类型 ifback
- js/sync.js:402 expr#402 param:callBack 引用了未声明的命名类型 clearCallback

## 错误侧（R42′）

`throw` 437 处（Error 5 / 非 Error 432），`catch` 141 处；可抛函数 184 个，其中无 `catch` 承接 143 个。含 `throw` 文件 79 个，含 `catch` 文件 71 个。

### ① 边界归一化（阻断）—— 51 处

`catch` 里读 `.message`/`.code` 前没有 `instanceof Error` 归一；抛字符串时这些字段恒 `undefined`。

| 文件:行 | 说明 |
|---|---|
| func/control_address_gps.js:94 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_address_list.js:484 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_address_list.js:509 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_address_list.js:564 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_address_list.js:570 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_black_id.js:140 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_business_limit.js:87 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_channel_repeat.js:253 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_combined_repeat.js:51 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_connect_to_gzctpay.js:284 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_crm_risk_customer.js:84 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_delivery_address_repeat.js:164 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_mobile_repeat.js:90 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_mt_rider.js:49 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_not_repeat_handling.js:75 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_phone_api.js:128 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_phone_segment.js:68 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_remove_blacklist.js:90 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_remove_blacklist.js:136 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_remove_blacklist.js:172 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_repeat_order.js:100 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_sms_template.js:83 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_stock_increase.js:140 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/control_yff_repeat_order.js:149 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/create_make_input.js:26 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/create_order.js:78 | catch 未归一就读 .code → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/create_patch.js:140 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/user_control.js:777 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| func/user_trans.js:608 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| js/ai.js:841 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| js/ai.js:951 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| js/ai.js:966 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| js/ai.js:971 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| js/ai.js:1057 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| js/ai.js:1070 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| js/ai.js:1075 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| js/util.js:86 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| js/util.js:786 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| js/util.js:805 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| routes/118.js:394 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| routes/130.js:84 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| routes/175活体成功.js:92 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| routes/189.js:130 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| routes/205提交订单.js:32 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| routes/42.js:454 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| routes/43.js:112 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| routes/531触客成功.js:207 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| routes/72.js:99 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| routes/72.js:145 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| routes/84.js:43 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |
| routes/91.js:117 | catch 未归一就读 .message → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e)) |

### ② 协议消费点（阻断）—— 63 处

迁移到 `Error` 后这些判断会静默失效（`typeof` 恒 false / `"x"` → `"Error: x"`），必须人判改写。

- func/ai_gen.js:1038 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- func/control_address_list.js:481 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/control_black_id.js:136 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/control_business_limit.js:83 e.includes(...) 按字符串处理错误：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/control_channel_repeat.js:250 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/control_crm_risk_customer.js:81 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/control_defense_label_verification.js:48 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/control_defense_label_verification.js:49 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- func/control_delivery_address_repeat.js:159 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/control_mt_rider.js:46 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/control_remove_blacklist.js:86 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/control_remove_blacklist.js:132 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/control_yff_repeat_order.js:144 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/create_intenorder.js:21 String(e)：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/create_intenorder.js:47 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- func/create_patch.js:137 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/create_sms.js:251 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- func/create_sms.js:307 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- func/create_workbench531.js:1014 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- func/create_workbench531.js:2009 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- func/man_set_status.js:44 String(e)：迁移到 Error 后判定恒 false 或用例失效，必须改写
- func/remind_task.js:208 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- func/remind_task.js:227 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- func/user_trans.js:33 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- js/util.js:78 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- routes/11.js:337 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/110.js:32 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/112.js:109 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/116.js:78 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/117.js:30 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/118.js:664 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/120.js:57 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/120.js:58 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/13过收费成功.js:94 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/17.js:30 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/17.js:85 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/17.js:217 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/178.js:345 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/182.js:127 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/182.js:1085 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/182.js:1137 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/182.js:1234 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/27.js:107 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/30.js:90 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/38质检预占.js:65 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- routes/42.js:97 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- routes/42.js:270 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/43.js:278 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/49.js:34 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/72.js:98 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/72.js:144 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/72.js:155 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/79.js:32 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/81.js:38 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/81.js:139 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/84.js:42 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/84.js:93 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/84.js:118 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/84.js:159 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/84.js:202 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/91.js:117 typeof e === "string" 守卫：迁移到 Error 后判定恒 false 或用例失效，必须改写
- routes/92稽核不通过.js:84 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费
- routes/92稽核通过.js:70 模板插值 ${e}：迁移到 Error 后输出从 "x" 变 "Error: x"，确认文案未被消费

### ③ 非 Error 抛出分级 —— 阻断 104 处 / 警告 328 处

边界可达（`main`／导出函数／模块顶层）为阻断；同文件封闭为警告，随重构收敛。

### ④ 可抛函数摘要（ErrorSummary，多站点位图 OR）

| 文件:行 | 函数 | throws | caught | families | hasMessage |
|---|---|---|---|---|---|
| func/ai_gen.js:12 | main | 1 | 否 | other | 否 |
| func/ai_gen.js:1033 | callEop | 2 | 是 | other | 否 |
| func/ai_offer_list.js:9 | main | 1 | 否 | other | 否 |
| func/control_accept.js:18 | verify | 3 | 否 | other | 否 |
| func/control_address_gps_limit.js:19 | verify | 1 | 否 | other | 否 |
| func/control_address_include.js:124 | next | 4 | 否 | other | 否 |
| func/control_address_list.js:74 | verify | 6 | 否 | other | 否 |
| func/control_address_list.js:251 | queryAddressLibraryConfiguration | 18 | 是 | other | 否 |
| func/control_address_risk.js:17 | verify | 2 | 否 | other | 否 |
| func/control_age_16.js:17 | verify | 2 | 否 | other | 否 |
| func/control_age_60.js:17 | verify | 2 | 否 | other | 否 |
| func/control_agent_black_business.js:17 | verify | 1 | 否 | other | 否 |
| func/control_agent_black_product.js:17 | verify | 1 | 否 | other | 否 |
| func/control_agent_in_province.js:20 | verify | 4 | 否 | other | 否 |
| func/control_agent_in_province.js:142 | sendSnOrOdMsg | 2 | 否 | other | 否 |
| func/control_agent_in_province.js:188 | sendMsg | 3 | 否 | other | 否 |
| func/control_audio_id.js:19 | verify | 3 | 否 | other | 否 |
| func/control_auto_blacklist.js:21 | verify | 3 | 否 | other | 否 |
| func/control_black_id.js:24 | verify | 5 | 是 | other | 否 |
| func/control_black_job_num.js:18 | verify | 1 | 否 | other | 否 |
| func/control_broadband_spec_check.js:18 | verify | 2 | 否 | other | 否 |
| func/control_business_limit.js:19 | verify | 2 | 是 | other | 否 |
| func/control_channel_repeat.js:42 | verify | 5 | 是 | other | 否 |
| func/control_combined_repeat.js:19 | verify | 6 | 是 | other | 否 |
| func/control_connect_to_gzctpay.js:19 | verify | 9 | 是 | other | 否 |
| func/control_counterfraud.js:21 | verify | 2 | 否 | other | 否 |
| func/control_crm_risk_customer.js:18 | verify | 2 | 是 | other | 否 |
| func/control_defense_label_verification.js:27 | verify | 2 | 是 | other | 否 |
| func/control_defense_label_verification.js:63 | checkDefenseLabel | 1 | 否 | other | 否 |
| func/control_delivery_address_repeat.js:19 | verify | 5 | 是 | other | 否 |
| func/control_different_source.js:19 | verify | 3 | 否 | other | 否 |
| func/control_ditribute_type.js:30 | verify | 1 | 否 | other | 否 |
| func/control_id_card.js:20 | verify | 6 | 否 | other | 否 |
| func/control_job_num_risk.js:18 | verify | 2 | 否 | other | 否 |
| func/control_mobile_repeat.js:68 | mobileRepeat | 4 | 是 | other | 否 |
| func/control_mt_rider.js:18 | verify | 3 | 是 | other | 否 |
| func/control_not_repeat_handling.js:27 | verify | 5 | 是 | other | 否 |
| func/control_phone.js:17 | verify | 2 | 否 | other | 否 |
| func/control_phone_api.js:82 | checkPhoneAvailability | 1 | 是 | other | 否 |
| func/control_phone_bill_recharge.js:27 | verify | 1 | 否 | other | 否 |
