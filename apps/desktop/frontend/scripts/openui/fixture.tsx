import { scenes, fence, smart } from './scenes';
import { createRoot } from 'react-dom/client';
import '../../src/index.css';
import { MemoStreamdown } from '@/features/chat/components/chat-stream/markdown-stream';
import { OpenUISession } from '@/features/chat/components/openui/session';
import { emptyView } from '@/features/chat/hooks/stream-view';
const program = `root = Stack([header,stats,chart,estimate],"column","l")
header = CardHeader("产品试用转化","最近四周 · 示例数据")
stats = Stack([a,b],"row","m")
a = Card([TextContent("新增试用","small"),TextContent("1,240","large-heavy")])
b = Card([TextContent("转化率","small"),TextContent("32.5%","large-heavy")])
chart = Tabs([TabItem("trend","趋势",[LineChart(labels,[Series("试用",[180,245,390,425]),Series("转化",[54,84,112,153])])]),TabItem("numbers","明细",[Table([Col("周次",labels),Col("试用",[180,245,390,425],"number")])])])
labels = ["第 1 周","第 2 周","第 3 周","第 4 周"]
$price = "80"
estimate = Card([CardHeader("估算订阅收入"),income,entry])
income = TextContent("预计每月 ¥" + ($price * 403),"large-heavy")
entry = Form("quote",Buttons([Button("调整方案",@ToAssistant("调整订阅方案","每月单价 " + $price))]),[FormControl("每位用户月费",Input("price","单价","number",{min:1},$price))])`;
const controls = `root = Card([header,field,notify,options,range,notes,calendar,period,submit])
header = Stack([CardHeader("订阅偏好"),Tag("草稿",Icon("rocket"),"sm","neutral"),IconButton("恢复默认",Icon("rotate-ccw"),@Reset($plan),"tertiary","small")],"row","s","center","between")
$plan = "month"
field = FormControl("计费周期",Select("period",[SelectItem("month","月付"),SelectItem("year","年付")],"选择周期",{},$plan))
notify = SwitchGroup("notifications",[SwitchItem("到期提醒","续订前一天通知","renew",true)])
options = CheckBoxGroup("channels",[CheckBoxItem("邮件通知","","email",false)])
range = Slider("priceRange","continuous",10,100,5,[20,80],"预算")
notes = FormControl("备注",TextArea("notes","选填",2))
calendar = FormControl("开始时间",DatePicker("date","single"))
period = FormControl("试用区间",DatePicker("trial","range"))
submit = Buttons([Button("保存偏好",@ToAssistant("保存偏好",$plan)),Button("恢复",@Reset($plan),"secondary")])`;
const live = location.search.includes('smart');
const text = location.search.includes('table-only')
	? smart.split('\n\n').slice(0, 2).join('\n\n')
	: location.search.includes('gallery')
		? scenes.map(fence).join('\n\n')
		: live
			? smart
			: [
					'```openui-lang',
					location.search.includes('controls') ? controls : program,
					'```',
				].join('\n');
const view = emptyView();
const listeners = new Set<() => void>();
view.usage.prompt = 1200;
view.items.push({ kind: 'assistant', text, streaming: false });
createRoot(document.getElementById('root')!).render(
	<OpenUISession.Provider
		value={{
			key: 'demo',
			view: () => view,
			subscribe: (fn) => {
				listeners.add(fn);
				return () => listeners.delete(fn);
			},
			send: async (value) => {
				document.body.dataset.sent = value;
			},
		}}
	>
		<MemoStreamdown surface="answer" visualAnswers text={text} />
		{live && (
			<button
				type="button"
				className="text-text-muted rounded-xl border px-3 py-1 text-xs"
				onClick={() => {
					view.usage.prompt += 100;
					listeners.forEach((fn) => fn());
				}}
			>
				模拟新增 100 个输入词元
			</button>
		)}
	</OpenUISession.Provider>
);
