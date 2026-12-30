// Offline fixtures exercise the same Markdown → OpenUI path as chat. No
// remote images, tools or model providers are needed for regression checks.
const image =
	'data:image/svg+xml,%3Csvg xmlns=%22http://www.w3.org/2000/svg%22 width=%22160%22 height=%2280%22%3E%3Crect width=%22160%22 height=%2280%22 fill=%22steelblue%22/%3E%3C/svg%3E';
const icon = 'IconText(Icon("clock"),"neutral","m","处理时间")';
const series = '["周一","周二","周三"],[Series("请求",[4,8,6])]';
const slices = '["内部","外部"],[20,80]';
export const scenes = [
	'Card([CardHeader("概览","最近三天"),InlineHeader("摘要","示例"),TextContent("运行正常"),Label("附注"),Separator(),Tag("已验证",Icon("check")),TagBlock(["前端","后端"]),TextCallout("info","提示","尚待复核"),Callout("success","完成","测试通过"),MarkDownRenderer("**合计** 18"),CodeBlock("js","const count = 18")])',
	'Stack([Accordion([AccordionItem("more","更多",[TextContent("详情")])]),Tabs([TabItem("a","表格",[Table([Col("项目",["甲","乙"])])])]),Steps([StepsItem("收集","样本")]),ListBlock([ListItem("记录","已完成")]),EntityList([{left:"总计",right:"18"}]),Modal("说明",true,[TextContent("示例对话框")])])',
	'Stack([Form("signup",Buttons([Button("提交",@ToAssistant("确认信息"))]),[FormControl("姓名",Input("person","请输入")),TextArea("memo","备注"),Select("type",[SelectItem("a","默认")],"选择"),DatePicker("date","single"),RadioGroup("area",[RadioItem("本地","设备","local")]),CheckBoxGroup("flags",[CheckBoxItem("同步","","sync")]),SwitchGroup("tips",[SwitchItem("提醒","","on")]),Slider("rank","continuous",0,10,1,[5],"数量")]),IconButton("更多",Icon("plus")),Chips("scope","multiple",[ChipItem("a","研发")]),OptionCards("plan","single",[OptionCard("a","基础")])])',
	'Stack([EditableTable("entries",[{type:"text",key:"name",header:"项目"}],[{id:"1",values:["项目甲"]}]),SectionBlock([SectionItem("summary","小结",[TextContent("已整理")])]),FollowUpBlock([FollowUpItem("继续分析")])])',
	...[
		'LineChart',
		'AreaChart',
		'BarChart',
		'HorizontalBarChart',
		'RadarChart',
	].map((name) => name + '(' + series + ')'),
	...['PieChart', 'RadialChart', 'SingleStackedBarChart'].map(
		(name) => name + '(' + slices + ')'
	),
	'ScatterChart([ScatterSeries("测试",[Point(1,2),Point(2,3)])])',
	'Stack([Image("图像","' +
		image +
		'"),ImageBlock("' +
		image +
		'","示意"),ImageGallery([{src:"' +
		image +
		'",alt:"预览"}]),ImageText("' +
		image +
		'","示例","预览"),ImageTextLarge("' +
		image +
		'","示例","封面")])',
	'Stack([ContextCardBlock([ContextCardItem("a","基础","月付"),ContextCardItem("b","标准","年付")]),OverviewCardBlock([OverviewCardItem("a",Text("text","试用"),MetricIndicatorInline("12")),OverviewCardItem("b",Text("text","转化"))]),SnippetCardBlock([SnippetCardItem("a",' +
		icon +
		',BoldText("text","20ms")),SnippetCardItem("b",' +
		icon +
		')])])',
	'Stack([VisualCardBlock([VisualCardItem(BoldText("text","本地"),"a"),VisualCardItem(BoldText("text","云端"),"b")]),CompositeCardBlock([CompositeCardItem("a",Text("text","产品甲"),[MetricIndicatorWithStrikethrough("79","单价","99")]),CompositeCardItem("b",Text("text","产品乙"))]),Carousel([[TextContent("第一张")],[TextContent("第二张")]])])',
	'Stack([Trend("销量",[["一月",2],["二月",4],["三月",3]]),Bars("请求",[["甲",5],["乙",2]]),Compare("前后",[["任务",4,3]]),Targets("计划",[["进度",6,8]]),Share("来源",[["网站",3],["邮件",1]])])',
	'Stack([Timeline("时间线",[["上午","开会","同步"]]),Options("选择",[["甲","快","贵"],["乙","便宜","慢"]]),DataTable("明细",[["名称","状态"],["版本","通过"]]),Milestones("步骤",[["测试","完成"]]),Metrics("指标",[["人数",4],["时长","1小时"]])])',
];
export const fence = (body: string) =>
	['```openui-lang', 'root = ' + body, '```'].join('\n');
export const smart = [
	'最近四周，新增试用从 180 人增长到 425 人。第三周增长最多，比前一周增加 145 人。',
	'| 周次 | 新增试用（人） | 付费转化（人） |\n| --- | --- | --- |\n| 第 1 周 | 180 | 54 |\n| 第 2 周 | 245 | 84 |\n| 第 3 周 | 390 | 112 |\n| 第 4 周 | 425 | 153 |',
	fence(
		'Card([CardHeader("会话用量","本地模拟数据"),TextContent("输入量 " + stats.prompt),FormControl("备注",Input("note","记录观察"))])\nstats = Query("session_stats",{},{prompt:0})'
	),
].join('\n\n');
